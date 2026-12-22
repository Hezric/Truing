use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub id: String,
    /// Canonical question including criteria and decision thresholds.
    pub semantics: String,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub path: String,
    pub line: usize,
    /// Exact input including all semantic context.
    pub state: String,
}
pub trait Extractor {
    fn extract(&self, rule: &Rule, path: &str, text: &str) -> Result<Vec<Slice>, String>;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Violation,
}
#[derive(Debug, PartialEq)]
pub struct Finding {
    pub rule_id: String,
    pub slice: Slice,
    pub verdict: Verdict,
    pub cached: bool,
}
pub type Key = [u8; 32];
pub trait Results {
    fn lookup(&self, key: &Key) -> Result<Option<Verdict>, String>;
    fn store(&mut self, key: Key, v: Verdict) -> Result<(), String>;
}
impl Results for HashMap<Key, Verdict> {
    fn lookup(&self, key: &Key) -> Result<Option<Verdict>, String> {
        Ok(self.get(key).copied())
    }
    fn store(&mut self, key: Key, v: Verdict) -> Result<(), String> {
        self.insert(key, v);
        Ok(())
    }
}
pub trait Engine {
    /// Resolve assets and start the backend lazily inside this call.
    fn infer(&mut self, rule: &Rule, state: &str) -> Result<Verdict, String>;
}
pub struct Profile<'a> {
    pub model_sha256: Key,
    /// Backend, prompt, slicer and inference settings.
    pub revision: &'a str,
}
impl Profile<'_> {
    pub fn check(
        &self,
        rule: &Rule,
        slice: Slice,
        results: &mut impl Results,
        engine: &mut impl Engine,
    ) -> Result<Finding, String> {
        let mut hash = Sha256::new();
        hash.update(b"truing-v1");
        hash.update(self.model_sha256);
        for part in [self.revision, &rule.id, &rule.semantics, &slice.state] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        let key = hash.finalize().into();
        let hit = results.lookup(&key)?;
        let verdict = match hit {
            Some(v) => v,
            None => {
                let v = engine.infer(rule, &slice.state)?;
                results.store(key, v)?;
                v
            }
        };
        Ok(Finding {
            rule_id: rule.id.clone(),
            slice,
            verdict,
            cached: hit.is_some(),
        })
    }
}
