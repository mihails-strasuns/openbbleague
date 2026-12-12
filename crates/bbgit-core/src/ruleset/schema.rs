//! Validation of ruleset data files against the JSON Schemas in `data/rulesets/schema/`.

use std::collections::HashMap;
use std::path::Path;

use jsonschema::{Retrieve, Uri, Validator};
use serde_json::Value;

use crate::error::io_err;
use crate::{Error, Result};

/// The schemas of one schema directory, compiled on demand.
pub struct SchemaSet {
    schemas: HashMap<String, Value>,
}

/// Resolves `$ref`s between schema files by their file name (`common.schema.json#/...`).
struct ByFileName(HashMap<String, Value>);

impl Retrieve for ByFileName {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> std::result::Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let name = uri.as_str().rsplit('/').next().unwrap_or_default();
        self.0
            .get(name)
            .cloned()
            .ok_or_else(|| format!("unknown schema {uri}").into())
    }
}

impl SchemaSet {
    /// Load every `*.schema.json` file in `dir`.
    pub fn load(dir: &Path) -> Result<Self> {
        let mut schemas = HashMap::new();
        for entry in std::fs::read_dir(dir).map_err(|e| io_err(dir, e))? {
            let path = entry.map_err(|e| io_err(dir, e))?.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.ends_with(".schema.json") {
                let text = std::fs::read_to_string(&path).map_err(|e| io_err(&path, e))?;
                schemas.insert(name.to_owned(), serde_json::from_str(&text)?);
            }
        }
        if schemas.is_empty() {
            return Err(Error::Invalid(format!(
                "no *.schema.json files in {}",
                dir.display()
            )));
        }
        Ok(SchemaSet { schemas })
    }

    fn validator(&self, data_file: &str) -> Result<Validator> {
        let schema_name = data_file.replace(".json", ".schema.json");
        let schema = self
            .schemas
            .get(&schema_name)
            .ok_or_else(|| Error::Invalid(format!("no schema {schema_name} for {data_file}")))?;
        jsonschema::options()
            .with_retriever(ByFileName(self.schemas.clone()))
            .build(schema)
            .map_err(|e| Error::Invalid(format!("schema {schema_name} does not compile: {e}")))
    }

    /// Validate one data file. The error lists up to five violations with their JSON paths.
    pub fn validate(&self, data_file: &str, doc: &Value) -> Result<()> {
        let validator = self.validator(data_file)?;
        let errors: Vec<String> = validator
            .iter_errors(doc)
            .take(5)
            .map(|e| format!("  at {}: {}", e.instance_path(), e))
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(Error::Invalid(format!(
                "{data_file} does not match its schema:\n{}",
                errors.join("\n")
            )))
        }
    }
}
