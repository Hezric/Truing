//! Content-addressed, persistent slice decisions.

use crate::{Key, Profile, Results, Rule, Slice, Verdict};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const ENTRY_HEADER: &[u8] = b"truing-slice-v1\n";
const PASS_BODY: &[u8] = b"pass\n";
const VIOLATION_BODY: &[u8] = b"violation\n";

/// Stable content key. Display path, line and slice order stay outside the key.
pub fn content_key(profile: &Profile<'_>, rule: &Rule, state: &str) -> Key {
    let mut hash = Sha256::new();
    hash.update(b"truing-v1");
    hash.update(profile.model_sha256);
    for part in [
        profile.revision,
        rule.id.as_str(),
        rule.semantics.as_str(),
        state,
    ] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize().into()
}

pub fn key_hex(key: &Key) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(64);
    for byte in key {
        text.push(HEX[(*byte >> 4) as usize] as char);
        text.push(HEX[(*byte & 0x0f) as usize] as char);
    }
    text
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Pass,
    NeedsReview,
    Blocking,
    Exempted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exemption {
    pub rule_id: String,
    pub path: Option<String>,
}

impl Exemption {
    pub fn rule(rule_id: impl Into<String>) -> Self {
        Self {
            rule_id: rule_id.into(),
            path: None,
        }
    }

    pub fn rule_path(rule_id: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            rule_id: rule_id.into(),
            path: Some(path.into()),
        }
    }

    pub fn applies(&self, rule: &Rule, slice: &Slice) -> bool {
        self.rule_id == rule.id
            && match &self.path {
                Some(path) => path == &slice.path,
                None => true,
            }
    }
}

/// Exemptions never enter the content key; they are recomputed
/// from a cached verdict on every run.
pub fn disposition(verdict: Verdict, exempt: bool) -> Disposition {
    match verdict {
        Verdict::Pass => Disposition::Pass,
        Verdict::Violation if exempt => Disposition::Exempted,
        Verdict::Violation => Disposition::Blocking,
    }
}

pub fn disposition_for(
    rule: &Rule,
    slice: &Slice,
    verdict: Verdict,
    exemption: Option<&Exemption>,
) -> Disposition {
    let exempt = exemption.is_some_and(|item| item.applies(rule, slice));
    disposition(verdict, exempt)
}

pub enum Cached {
    Confirmed(Verdict),
    Pending(Review),
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub reason: ReviewReason,
    pub primary_probability: Option<f64>,
    pub flip_probability: Option<f64>,
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReason {
    FlipInconsistent,
    MissingProbability,
    LowConfidence,
}
impl ReviewReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::FlipInconsistent => "flip_inconsistent",
            Self::MissingProbability => "missing_probability",
            Self::LowConfidence => "low_confidence",
        }
    }
}

const REVIEW_HEADER: &[u8] = b"truing-review-v1\n";

/// Directory of content-addressed verdict files.
///
/// Each entry is written through a synced temporary file and renamed into
/// place. A review has a separate format so legacy readers fail closed.
#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
    refreshed: Option<std::collections::HashSet<Key>>,
}

impl DiskCache {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, String> {
        let root = root.into();
        fs::create_dir_all(&root)
            .map_err(|err| format!("cache directory {}: {err}", root.display()))?;
        Ok(Self {
            root,
            refreshed: None,
        })
    }
    pub fn recheck_review(mut self, enabled: bool) -> Self {
        self.refreshed = enabled.then(Default::default);
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn entry_path(&self, key: &Key) -> PathBuf {
        self.root.join(format!("{}.verdict", key_hex(key)))
    }

    pub fn lookup_entry(&self, key: &Key) -> Result<Option<Verdict>, String> {
        match self.decision(key)? {
            Some(Cached::Confirmed(v)) => Ok(Some(v)),
            Some(Cached::Pending(_)) => Err("pending review requires the decision API".into()),
            None => Ok(None),
        }
    }

    fn read(&self, key: &Key) -> Result<Option<Cached>, String> {
        let path = self.entry_path(key);
        if crate::extract::is_reparse_or_symlink(&path) {
            return Err("linked cache entry".into());
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("cache read {}: {err}", path.display())),
        };
        if let Some(data) = bytes.strip_prefix(REVIEW_HEADER) {
            let review: Review =
                serde_json::from_slice(data).map_err(|_| "invalid review entry")?;
            if [review.primary_probability, review.flip_probability]
                .into_iter()
                .flatten()
                .any(|p| !(0.0..=1.0).contains(&p))
            {
                return Err("invalid review probability".into());
            }
            return Ok(self
                .refreshed
                .as_ref()
                .is_none_or(|keys| keys.contains(key))
                .then_some(Cached::Pending(review)));
        }
        decode_entry(&bytes)
            .map(|v| Some(Cached::Confirmed(v)))
            .map_err(|why| format!("{}: {why}", path.display()))
    }

    pub fn store_entry(&self, key: &Key, verdict: Verdict) -> Result<(), String> {
        fs::create_dir_all(&self.root)
            .map_err(|err| format!("cache directory {}: {err}", self.root.display()))?;
        let mut payload = Vec::with_capacity(ENTRY_HEADER.len() + 12);
        payload.extend_from_slice(ENTRY_HEADER);
        match verdict {
            Verdict::Pass => payload.extend_from_slice(PASS_BODY),
            Verdict::Violation => payload.extend_from_slice(VIOLATION_BODY),
        }
        atomic_write(&self.root, &self.entry_path(key), &payload)
    }
}

impl Results for DiskCache {
    fn decision(&self, key: &Key) -> Result<Option<Cached>, String> {
        self.read(key)
    }
    fn store_review(&mut self, key: Key, review: Review) -> Result<(), String> {
        let mut bytes = REVIEW_HEADER.to_vec();
        serde_json::to_writer(&mut bytes, &review).map_err(|_| "invalid review")?;
        atomic_write(&self.root, &self.entry_path(&key), &bytes)?;
        if let Some(keys) = &mut self.refreshed {
            keys.insert(key);
        }
        Ok(())
    }
    fn lookup(&self, key: &Key) -> Result<Option<Verdict>, String> {
        self.lookup_entry(key)
    }

    fn store(&mut self, key: Key, verdict: Verdict) -> Result<(), String> {
        self.store_entry(&key, verdict)
    }
}

fn decode_entry(bytes: &[u8]) -> Result<Verdict, String> {
    let body = bytes
        .strip_prefix(ENTRY_HEADER)
        .ok_or_else(|| "unknown cache entry format".to_string())?;
    if body == PASS_BODY {
        Ok(Verdict::Pass)
    } else if body == VIOLATION_BODY {
        Ok(Verdict::Violation)
    } else {
        Err("unknown verdict in cache entry".to_string())
    }
}

fn atomic_write(root: &Path, target: &Path, payload: &[u8]) -> Result<(), String> {
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
    file.write_all(payload)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(target).map_err(|e| e.to_string())?;
    Ok(())
}
