use crate::{
    engine::EngineError,
    extract::path_contains,
    rules::{SCHEMA_VERSION, is_lower_hex_sha},
};
use schemars::JsonSchema;
use serde::Deserialize;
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
        let reply: serde_json::Value = serde_json::from_str(body)
            .map_err(|_| EngineError::InvalidResponse("invalid JSON".into()))?;
        if self
            .model_sha256
            .as_ref()
            .is_some_and(|s| reply["model_sha256"] != *s)
            || self
                .expected_fingerprint
                .as_ref()
                .is_some_and(|s| reply["system_fingerprint"] != *s)
        {
            return Err(EngineError::Config(
                "missing or unexpected model identity".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
