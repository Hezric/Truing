pub mod cache;
pub mod engine;
pub mod extract;
pub mod policy;
pub mod rules;
pub mod scope;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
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
    fn decision(&self, key: &Key) -> Result<Option<cache::Cached>, String> {
        self.lookup(key).map(|v| v.map(cache::Cached::Confirmed))
    }
    fn store_review(&mut self, _key: Key, _review: cache::Review) -> Result<(), String> {
        Ok(())
    }
    fn lookup(&self, key: &Key) -> Result<Option<Verdict>, String>;
    fn store(&mut self, key: Key, v: Verdict) -> Result<(), String>;
    /// Optional cross-process singleflight guard held while computing a miss.
    fn lock_key(&self, _key: &Key) -> Result<Option<Box<dyn std::any::Any>>, String> {
        Ok(None)
    }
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
        let state = cache::normalize_content(&slice.state);
        let key = cache::content_key(self, rule, &state);
        if let Some(verdict) = results.lookup(&key)? {
            return Ok(Finding {
                rule_id: rule.id.clone(),
                slice,
                verdict,
                cached: true,
            });
        }
        let _guard = results.lock_key(&key)?;
        if let Some(verdict) = results.lookup(&key)? {
            return Ok(Finding {
                rule_id: rule.id.clone(),
                slice,
                verdict,
                cached: true,
            });
        }
        let verdict = engine.infer(rule, &state)?;
        results.store(key, verdict)?;
        Ok(Finding {
            rule_id: rule.id.clone(),
            slice,
            verdict,
            cached: false,
        })
    }
}
