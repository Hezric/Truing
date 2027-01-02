use crate::{
    engine::EngineError,
    extract::path_contains,
    rules::{SCHEMA_VERSION, is_lower_hex_sha},
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[schemars(range(min = 1, max = 1))]
    schema_version: u32,
    pub endpoint: Option<String>,
    #[serde(default)]
    allow_remote: bool,
    pub expected_fingerprint: Option<String>,
    #[schemars(regex(pattern = r"^[a-f0-9]{64}$"))]
    pub model_sha256: Option<String>,
    /// Optional ceiling for sustained inference duty, in percent (1..=100).
    #[schemars(range(min = 1, max = 100))]
    pub gpu_utilization_limit: Option<u8>,
    #[serde(default)]
    deny_roots: Vec<PathBuf>,
    #[serde(default)]
    loopback_only_roots: Vec<PathBuf>,
}

// Resolve the account independently of HOME, USERPROFILE and project-controlled overrides.
pub fn account_home() -> Result<PathBuf, EngineError> {
    #[cfg(windows)]
    let home = known_folders::get_known_folder_path(known_folders::KnownFolder::Profile);
    #[cfg(unix)]
    let home = nix::unistd::User::from_uid(nix::unistd::Uid::current())
        .ok()
        .flatten()
        .map(|u| u.dir);
    home.filter(|p| p.is_absolute())
        .ok_or_else(|| EngineError::Config("cannot locate account profile".into()))
}

fn invalid() -> EngineError {
    EngineError::Config("invalid host policy".into())
}

fn write_canonical_json(value: &Value, out: &mut String) -> Option<()> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => out.push_str(&value.to_string()),
        Value::String(value) => out.push_str(&serde_json::to_string(value).ok()?),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).ok()?);
                out.push(':');
                write_canonical_json(&map[key], out)?;
            }
            out.push('}');
        }
    }
    Some(())
}

/// Stable SHA-256 token for a gateway fingerprint object. The canonical JSON
/// uses sorted object keys, compact separators and UTF-8, matching the Python
/// deploy/gateway protocol so the existing `expected_fingerprint` pin binds the
/// engine, runtime and inference parameters without a request on cache hits.
pub fn fingerprint_digest(fingerprint: &Value) -> Option<String> {
    if !fingerprint.is_object() {
        return None;
    }
    let mut canonical = String::new();
    write_canonical_json(fingerprint, &mut canonical)?;
    let digest = Sha256::digest(canonical.as_bytes());
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn resolve(path: &Path) -> Result<PathBuf, EngineError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(invalid());
    }
    // Missing policy roots and cache directories inherit their nearest existing ancestor.
    for parent in path.ancestors() {
        match fs::symlink_metadata(parent) {
            Ok(_) => {
                return Ok(fs::canonicalize(parent)
                    .map_err(|_| invalid())?
                    .join(path.strip_prefix(parent).unwrap()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(invalid()),
        }
    }
    Err(invalid())
}

fn overlaps(roots: &[PathBuf], path: &Path) -> bool {
    roots
        .iter()
        .any(|r| path_contains(r, path) || path_contains(path, r))
}

pub fn loopback(endpoint: &str) -> Result<bool, EngineError> {
    let uri = endpoint.parse::<ureq::http::Uri>().map_err(|_| invalid())?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.authority().is_none_or(|a| a.as_str().contains('@'))
        || uri.query().is_some()
        || endpoint.contains(['#', '\\'])
    {
        return Err(invalid());
    }
    Ok(matches!(
        uri.host(),
        Some("127.0.0.1" | "[::1]" | "localhost")
    ))
}

impl Policy {
    pub fn load(home: &Path) -> Result<Self, EngineError> {
        let path = home.join(".config/truing/policy.yaml");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    schema_version: SCHEMA_VERSION,
                    ..Default::default()
                });
            }
            Err(_) => return Err(invalid()),
            Ok(_) => {}
        }
        let data = fs::read_to_string(path).map_err(|_| invalid())?;
        let mut policy: Self = oneyaml::from_str(&data).map_err(|_| invalid())?;
        if policy.schema_version != SCHEMA_VERSION
            || policy
                .model_sha256
                .as_deref()
                .is_some_and(|v| !is_lower_hex_sha(v))
            || policy
                .expected_fingerprint
                .as_ref()
                .is_some_and(|v| v.trim().is_empty())
            || policy
                .gpu_utilization_limit
                .is_some_and(|v| !(1..=100).contains(&v))
        {
            return Err(invalid());
        }
        if let Some(endpoint) = &policy.endpoint {
            loopback(endpoint)?;
        }
        for path in policy
            .deny_roots
            .iter_mut()
            .chain(&mut policy.loopback_only_roots)
        {
            *path = resolve(path)?;
        }
        Ok(policy)
    }
    pub fn gpu_utilization_limit(&self) -> u8 {
        self.gpu_utilization_limit.unwrap_or(100)
    }
    pub fn check_path(&self, path: &Path) -> Result<(), EngineError> {
        if overlaps(&self.deny_roots, path) {
            return Err(EngineError::Privacy("path denied by host policy".into()));
        }
        Ok(())
    }
    pub fn cache_path(&self, path: &Path) -> Result<PathBuf, EngineError> {
        let path = resolve(&std::path::absolute(path).map_err(|_| invalid())?)?;
        self.check_path(&path)?;
        Ok(path)
    }
    pub fn check_endpoint(&self, root: &Path, endpoint: &str) -> Result<(), EngineError> {
        self.check_path(root)?;
        if self.endpoint.as_deref().is_some_and(|s| s != endpoint) {
            return Err(EngineError::Config("endpoint pinned by host policy".into()));
        }
        if !loopback(endpoint)? {
            if overlaps(&self.loopback_only_roots, root) {
                return Err(EngineError::Privacy("host policy requires loopback".into()));
            }
            if !self.allow_remote || self.endpoint.is_none() || !endpoint.starts_with("https://") {
                return Err(EngineError::Privacy(
                    "remote inference requires an explicitly allowed HTTPS endpoint".into(),
                ));
            }
        }
        Ok(())
    }
    pub fn check_digest(&mut self, requested: Option<&str>) -> Result<(), EngineError> {
        if let Some(sha) = requested {
            if !is_lower_hex_sha(sha) || self.model_sha256.as_deref().is_some_and(|s| s != sha) {
                return Err(EngineError::Config(
                    "invalid or conflicting model digest".into(),
                ));
            }
            self.model_sha256 = Some(sha.into());
        }
        Ok(())
    }
    pub fn verify_response(&self, body: &str) -> Result<(), EngineError> {
        if self.model_sha256.is_none() && self.expected_fingerprint.is_none() {
            return Ok(());
        }
        let reply: Value = serde_json::from_str(body)
            .map_err(|_| EngineError::InvalidResponse("invalid JSON".into()))?;
        if self
            .model_sha256
            .as_ref()
            .is_some_and(|s| reply["model_sha256"] != *s)
        {
            return Err(EngineError::Config(
                "missing or unexpected model identity".into(),
            ));
        }
        let fingerprint_object = reply.get("fingerprint");
        if let (Some(pin), Some(Value::Object(object))) = (&self.model_sha256, fingerprint_object)
            && object.get("model_sha256").and_then(Value::as_str) != Some(pin.as_str())
        {
            return Err(EngineError::Config(
                "missing or unexpected model identity".into(),
            ));
        }
        if let Some(expected) = &self.expected_fingerprint {
            let observed = match reply.get("system_fingerprint") {
                Some(Value::String(value)) => Some(value.clone()),
                Some(Value::Null) | None => fingerprint_object.and_then(fingerprint_digest),
                Some(_) => None,
            };
            if observed.as_deref() != Some(expected.as_str()) {
                return Err(EngineError::Config(
                    "missing or unexpected model identity".into(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_digest_matches_canonical_gateway_protocol() {
        let fingerprint = serde_json::json!({"protocol": 1, "model": "m"});
        assert_eq!(
            fingerprint_digest(&fingerprint).unwrap(),
            "27b3f43d954596c09ced60c6a2d6dfeff68d77ddc11c163bd09d59033be0f0e7"
        );
        assert!(fingerprint_digest(&serde_json::json!(["m"])).is_none());
    }

    #[test]
    fn response_identity_accepts_gateway_fingerprint_or_system_fingerprint() {
        let fingerprint = serde_json::json!({
            "runtime_id": "runtime-a",
            "params_sha256": "b".repeat(64),
            "model_sha256": "a".repeat(64)
        });
        let digest = fingerprint_digest(&fingerprint).unwrap();
        let policy = Policy {
            schema_version: 1,
            endpoint: None,
            allow_remote: false,
            expected_fingerprint: Some(digest.clone()),
            model_sha256: Some("a".repeat(64)),
            gpu_utilization_limit: None,
            deny_roots: Vec::new(),
            loopback_only_roots: Vec::new(),
        };
        let model = "a".repeat(64);
        let object_only = serde_json::json!({"model_sha256": model, "fingerprint": fingerprint});
        assert!(policy.verify_response(&object_only.to_string()).is_ok());
        let both = serde_json::json!({
            "model_sha256": model,
            "system_fingerprint": digest,
            "fingerprint": fingerprint
        });
        assert!(policy.verify_response(&both.to_string()).is_ok());
        for bad in [
            serde_json::json!({"model_sha256": model, "answers": {}}),
            serde_json::json!({"model_sha256": model, "fingerprint": {"runtime_id": "runtime-b"}}),
            serde_json::json!({"model_sha256": model, "fingerprint": "not-an-object"}),
            serde_json::json!({"model_sha256": model, "system_fingerprint": "wrong"}),
            serde_json::json!({
                "model_sha256": model,
                "system_fingerprint": "wrong",
                "fingerprint": fingerprint
            }),
        ] {
            assert!(policy.verify_response(&bad.to_string()).is_err(), "{bad}");
        }
        let wrong_model_object = serde_json::json!({
            "model_sha256": model,
            "fingerprint": {"model_sha256": "c".repeat(64)}
        });
        assert!(
            policy
                .verify_response(&wrong_model_object.to_string())
                .is_err()
        );
    }

    #[test]
    fn gpu_utilization_limit_defaults_to_100_and_validates_range() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".config/truing");
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            Policy::load(home.path()).unwrap().gpu_utilization_limit(),
            100
        );
        for value in [1, 80, 100] {
            fs::write(
                dir.join("policy.yaml"),
                format!("schema_version: 1\ngpu_utilization_limit: {value}\n"),
            )
            .unwrap();
            assert_eq!(
                Policy::load(home.path()).unwrap().gpu_utilization_limit(),
                value
            );
        }
        for text in [
            "schema_version: 1\ngpu_utilization_limit: 0\n",
            "schema_version: 1\ngpu_utilization_limit: 101\n",
            "schema_version: 1\ngpu_utilization_limit: -1\n",
            "schema_version: 1\ngpu_utilization_limit: high\n",
        ] {
            fs::write(dir.join("policy.yaml"), text).unwrap();
            assert!(Policy::load(home.path()).is_err(), "{text}");
        }
    }
}
