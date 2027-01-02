use crate::extract::{
    self, ExtractKind, ExtractStats, Piece, note_fact, prescan_text, prescan_value, sha256_text,
};
use crate::scope::Scope;
use crate::{Extractor, Rule, Slice, Verdict};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const SCHEMA_VERSION: u32 = 1;
pub const POLICY_REVISION: u32 = 1;
pub const SLICER_VERSION: &str = "truing-slicer-1";
pub const CONTEXT_TOKEN_LIMIT: usize = 4096;
pub const OUTPUT_RESERVE_TOKENS: usize = 224;
pub const CHAT_OVERHEAD_TOKENS: usize = 64;
pub const PROMPT_SAFETY_FACTOR: f64 = 1.12;
pub const MAX_SLICE_CHARS: usize = 2800;
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.8;
pub const RUBRIC_RELATIVE: &str = "rubric.yaml";

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Primitive {
    Noul,
    Choice,
    Score,
}

impl Primitive {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Noul => "noul",
            Self::Choice => "choice",
            Self::Score => "score",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Criteria {
    Choice(Vec<(String, String)>),
    Score(Vec<(String, String)>),
}

impl Criteria {
    pub fn entries(&self) -> &[(String, String)] {
        match self {
            Self::Choice(entries) | Self::Score(entries) => entries,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selector {
    #[schemars(length(min = 1))]
    pub paths: Vec<String>,
    pub extract: ExtractKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChoicesFrom {
    pub path: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exemption {
    pub path: String,
    pub slice_sha: String,
    pub rule_sha: String,
    pub reason: String,
    pub created: Option<Date>,
    pub expires: Date,
}

impl Exemption {
    pub fn is_expired(&self, today: Date) -> bool {
        today > self.expires
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Prefilter {
    None,
    NoteFact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefilterDecision {
    Skip,
    Verdict(Verdict),
}

pub use chrono::NaiveDate as Date;
pub fn today_utc() -> Date {
    chrono::DateTime::<chrono::Utc>::from(SystemTime::now()).date_naive()
}
fn parse_date(text: &str) -> Result<Date, String> {
    text.parse::<Date>()
        .ok()
        .filter(|date| date.to_string() == text)
        .ok_or_else(|| "expected YYYY-MM-DD".into())
}
#[derive(Debug, Clone, PartialEq)]
pub struct RuleSpec {
    pub id: String,
    pub selector: Selector,
    pub primitive: Primitive,
    pub instructions: String,
    pub axis_definitions: String,
    pub criteria: Option<Criteria>,
    pub violation_options: Vec<String>,
    pub choices_from: Option<ChoicesFrom>,
    /// Resolved choice source mapping, sorted by key in canonical JSON.
    pub resolved_choices: Value,
    pub exemptions: Vec<Exemption>,
    pub allow_empty: bool,
    pub min_confidence: f64,
    pub flip: bool,
    pub prefilter: Prefilter,
    pub rule_sha: String,
    pub context_sha: String,
    pub slicer_version: String,
    pub slice_budget: usize,
    /// Canonical question including criteria and decision thresholds.
    pub semantics: String,
}

impl RuleSpec {
    pub fn render_instructions(&self) -> String {
        render_instructions_from(
            &self.instructions,
            &self.axis_definitions,
            &resolved_choices_json(&self.resolved_choices),
        )
    }

    pub fn to_rule(&self) -> Rule {
        Rule {
            id: self.id.clone(),
            semantics: self.semantics.clone(),
        }
    }

    pub fn extract_pieces(&self, path: &str, text: &str) -> Result<Vec<Piece>, String> {
        extract::extract_with_context(
            self.selector.extract,
            self.slice_budget,
            path,
            text,
            &self.selector.fields,
            "",
        )
    }

    pub fn collect(
        &self,
        root: &Path,
        state_path: Option<&Path>,
    ) -> Result<(Vec<Piece>, ExtractStats), String> {
        self.collect_in(&Scope::full(root)?, state_path, None)
    }
    pub fn collect_in(
        &self,
        scope: &Scope,
        state_path: Option<&Path>,
        config: Option<&Config>,
    ) -> Result<(Vec<Piece>, ExtractStats), String> {
        let root = &scope.root;
        let Some(pattern) = extract::delivery_pattern(&self.selector.paths) else {
            return extract::collect_in(
                scope,
                &self.selector,
                self.slice_budget,
                state_path,
                config,
                &self.id,
            );
        };
        let home = crate::policy::account_home().map_err(|_| "cannot locate account profile")?;
        let dir = extract::delivery_dir(&home, root)?;
        if !dir.try_exists().map_err(|e| e.to_string())? {
            return Ok(Default::default());
        }
        let (mut pieces, mut stats) = extract::collect_repo(
            &dir,
            &[pattern.into()],
            self.selector.extract,
            self.slice_budget,
            state_path,
        )?;
        for blocked in &mut stats.blocked_paths {
            blocked.path.insert_str(0, "@delivery/");
        }
        for piece in &mut pieces {
            piece.path.insert_str(0, "@delivery/");
        }
        Ok((pieces, stats))
    }

    /// Deterministic prefilter hook: returns a decision when the slice can be
    /// settled without a model call, or `None` when the model is required.
    pub fn prefilter_slice(&self, slice: &Slice) -> Option<PrefilterDecision> {
        self.prefilter_text(&slice.state)
    }
    pub fn prefilter_piece(&self, piece: &Piece) -> Option<PrefilterDecision> {
        self.prefilter_text(&piece.state[piece.prefilter_start..])
    }
    fn prefilter_text(&self, text: &str) -> Option<PrefilterDecision> {
        match self.prefilter {
            Prefilter::None => None,
            Prefilter::NoteFact => {
                if note_fact(text) {
                    Some(PrefilterDecision::Skip)
                } else {
                    None
                }
            }
        }
    }

    pub fn needs_model(&self, slice: &Slice) -> bool {
        self.prefilter_slice(slice).is_none()
    }

    pub fn exemption_applies(&self, slice: &Slice) -> bool {
        self.exemption_applies_on(&slice.path, &slice.state, today_utc())
    }

    pub fn exemption_applies_on(&self, path: &str, state: &str, today: Date) -> bool {
        let slice_sha = sha256_text(state);
        self.exemptions.iter().any(|item| {
            item.path == path
                && item.slice_sha == slice_sha
                && item.rule_sha == self.rule_sha
                && !item.reason.trim().is_empty()
                && !item.is_expired(today)
        })
    }

    pub fn expired_exemptions(&self, today: Date) -> Vec<&Exemption> {
        self.exemptions
            .iter()
            .filter(|item| item.is_expired(today))
            .collect()
    }
}

impl Extractor for RuleSpec {
    fn extract(&self, _rule: &Rule, path: &str, text: &str) -> Result<Vec<Slice>, String> {
        Ok(self
            .extract_pieces(path, text)?
            .into_iter()
            .map(Slice::from)
            .collect())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rubric {
    pub bases: Vec<String>,
    pub schema_version: u32,
    pub rules: Vec<RuleSpec>,
    pub path: Option<PathBuf>,
    pub sha256: String,
}

fn resolved_choices_json(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap()
}
fn render_instructions_from(
    instructions: &str,
    axis_definitions: &str,
    choices_json: &str,
) -> String {
    let axis = axis_definitions.trim();
    let mut text = instructions
        .replace("{{axis_definitions}}", axis)
        .replace("{{resolved_choices}}", choices_json);
    text = text.trim().to_string();
    if !axis.is_empty() && !text.contains(axis) {
        text.push_str("\n\n");
        text.push_str(axis);
    }
    text
}

fn is_relative_selector_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed == "." {
        return false;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    !trimmed.split(['/', '\\']).any(|part| part == "..")
}

pub fn is_lower_hex_sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RubricFile {
    #[schemars(range(min = 1, max = 1))]
    schema_version: u32,
    extends: Option<String>,
    #[serde(default)]
    rules: Vec<RuleFile>,
    #[serde(default)]
    exemptions: std::collections::BTreeMap<String, Vec<Binding>>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RuleFile {
    #[schemars(regex(pattern = r"^[a-z0-9]+(-[a-z0-9]+)*$"))]
    id: String,
    selector: Selector,
    primitive: Primitive,
    #[schemars(length(min = 1))]
    instructions: String,
    #[serde(default)]
    axis_definitions: String,
    criteria: Option<Options>,
    #[serde(default)]
    violation_options: Vec<String>,
    choices_from: Option<ChoicesFrom>,
    #[serde(default)]
    exemptions: Vec<Binding>,
    #[serde(default)]
    allow_empty: bool,
    #[serde(default = "default_confidence")]
    #[schemars(range(max = 1.0), extend("exclusiveMinimum"=0.5))]
    min_confidence: f64,
    #[schemars(extend("const"=true))]
    flip: bool,
    prefilter: Option<Prefilter>,
}

fn default_confidence() -> f64 {
    DEFAULT_MIN_CONFIDENCE
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
enum Options {
    #[schemars(with = "std::collections::BTreeMap<String,String>")]
    Named(serde_json::Map<String, Value>),
    Scores(Vec<String>),
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Binding {
    path: String,
    slice_sha: String,
    rule_sha: String,
    reason: String,
    created: Option<String>,
    expires: Option<String>,
}

fn parse_exemption(rule_id: &str, b: Binding, today: Date) -> Result<Exemption, String> {
    let Binding {
        path,
        slice_sha,
        rule_sha,
        reason,
        created: created_text,
        expires: expires_text,
    } = b;
    if reason.trim().is_empty() || created_text.is_none() && expires_text.is_none() {
        return Err("exemption requires a reason and validity date".into());
    }
    if !is_lower_hex_sha(&rule_sha)
        || !is_lower_hex_sha(&slice_sha)
        || !is_relative_selector_path(&path)
        || path
            .split(['/', '\\'])
            .any(|part| part == "." || part.is_empty())
    {
        return Err(format!("{rule_id}: invalid exemption binding"));
    }
    let created = match &created_text {
        Some(text) => Some(
            parse_date(text)
                .map_err(|_| format!("{rule_id}: invalid exemption validity (maximum 90 days)"))?,
        ),
        None => None,
    };
    let expires = match &expires_text {
        Some(text) => parse_date(text)
            .map_err(|_| format!("{rule_id}: invalid exemption validity (maximum 90 days)"))?,
        None => created.unwrap_or(today) + chrono::Days::new(30),
    };
    let effective_created = created.unwrap_or(today);
    if effective_created > today
        || (expires - effective_created).num_days() > 90
        || (created.is_some() && expires < effective_created)
    {
        return Err(format!(
            "{rule_id}: invalid exemption validity (maximum 90 days)"
        ));
    }
    Ok(Exemption {
        path,
        slice_sha,
        rule_sha,
        reason,
        created,
        expires,
    })
}

fn choices(root: &Scope, source: &ChoicesFrom) -> Result<Value, String> {
    if !is_relative_selector_path(&source.path) || source.keys.is_empty() {
        return Err("invalid choices_from".into());
    }
    let path = root.resolve(Path::new(&source.path))?;
    let raw = root.read(&path)?;
    let data: Value = oneyaml::from_str(&raw).map_err(|_| "invalid choices_from source")?;
    let mut result = json!({});
    for key in &source.keys {
        result[key] = match &data[key] {
            Value::Object(map) => json!(map.keys().collect::<Vec<_>>()),
            Value::Array(items) => json!(items),
            _ => return Err("missing or invalid choices_from key".into()),
        };
    }
    prescan_value(&result)?;
    Ok(result)
}

fn compile(root: &Scope, input: RuleFile, today: Date) -> Result<RuleSpec, String> {
    let mut semantic = serde_json::to_value(&input).map_err(|e| e.to_string())?;
    let fields = semantic.as_object_mut().unwrap();
    fields.shift_remove("exemptions");
    let RuleFile {
        id,
        selector,
        primitive,
        instructions,
        axis_definitions,
        criteria,
        violation_options,
        choices_from,
        exemptions,
        allow_empty,
        min_confidence,
        flip,
        prefilter,
    } = input;
    if !id.split('-').all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    }) || !flip
        || instructions.trim().is_empty()
        || !(0.5 < min_confidence && min_confidence <= 1.)
        || (selector.extract == ExtractKind::JsonFields) == selector.fields.is_empty()
        || selector
            .fields
            .iter()
            .any(|field| field.split('.').any(str::is_empty) || prescan_text(field).is_err())
        || selector.paths.is_empty()
        || selector.paths.iter().any(|p| {
            (p.starts_with("@delivery/") && extract::delivery_pattern(&selector.paths).is_none())
                || !is_relative_selector_path(p)
                || p.contains(['\\', ':'])
                || p.split('/')
                    .any(|c| c.is_empty() || globset::Glob::new(c).is_err())
        })
    {
        return Err("invalid rule id, selector, instructions, flip or confidence".into());
    }
    let pairs = match criteria {
        Some(Options::Named(m)) => m
            .into_iter()
            .map(|(k, v)| Ok((k, v.as_str().ok_or("invalid criterion")?.to_owned())))
            .collect::<Result<Vec<_>, String>>()?,
        Some(Options::Scores(v)) if primitive == Primitive::Score => v
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        None => vec![],
        _ => return Err("invalid criteria".into()),
    };
    if pairs
        .iter()
        .any(|(k, v)| k.trim().is_empty() || v.trim().is_empty())
    {
        return Err("empty criterion".into());
    }
    let criteria = match primitive {
        Primitive::Choice
            if pairs.len() >= 2
                && !violation_options.is_empty()
                && violation_options.iter().collect::<HashSet<_>>().len()
                    == violation_options.len()
                && violation_options
                    .iter()
                    .all(|v| pairs.iter().any(|(k, _)| k == v)) =>
        {
            Some(Criteria::Choice(pairs))
        }
        Primitive::Noul if pairs.is_empty() && violation_options.is_empty() => None,
        Primitive::Score if !pairs.is_empty() && violation_options.is_empty() => {
            Some(Criteria::Score(pairs))
        }
        _ => return Err("criteria or violation_options do not match primitive".into()),
    };
    let resolved_choices = if let Some(source) = &choices_from {
        if axis_definitions.trim().is_empty() {
            return Err("choices_from requires axis_definitions".into());
        }
        choices(root, source)?
    } else {
        json!({})
    };
    let exemptions = exemptions
        .into_iter()
        .map(|b| parse_exemption(&id, b, today))
        .collect::<Result<_, _>>()?;
    let prefilter = prefilter.unwrap_or(if selector.extract == ExtractKind::NoteFactResidual {
        Prefilter::NoteFact
    } else {
        Prefilter::None
    });
    let version = match selector.extract {
        ExtractKind::MarkdownSections => "truing-slicer-3",
        ExtractKind::MarkdownOverview => "truing-slicer-2",
        _ => SLICER_VERSION,
    };
    let slicer_version = format!("{version}:{}", selector.extract.as_str());
    let context_sha = sha256_text(&json!([axis_definitions, resolved_choices]).to_string());
    let rule_sha =
        sha256_text(&json!([semantic, context_sha, slicer_version, POLICY_REVISION]).to_string());
    let mut spec = RuleSpec {
        id,
        selector,
        primitive,
        instructions,
        axis_definitions,
        criteria,
        violation_options,
        choices_from,
        resolved_choices,
        exemptions,
        allow_empty,
        min_confidence,
        flip,
        prefilter,
        rule_sha,
        context_sha,
        slicer_version,
        slice_budget: 0,
        semantics: String::new(),
    };
    validate_model_text(&spec)?;
    spec.semantics = render_semantics(&spec);
    prescan_text(&spec.semantics)?;
    let tokens = (extract::estimate_tokens(&spec.semantics) * PROMPT_SAFETY_FACTOR).ceil() as usize;
    spec.slice_budget = (CONTEXT_TOKEN_LIMIT - OUTPUT_RESERVE_TOKENS - CHAT_OVERHEAD_TOKENS)
        .checked_sub(tokens)
        .filter(|n| *n > 0)
        .ok_or("prompt exceeds context budget")?
        .min(MAX_SLICE_CHARS);
    Ok(spec)
}
fn render_semantics(spec: &RuleSpec) -> String {
    let mut text = spec.render_instructions();
    if let Some(criteria) = &spec.criteria {
        text.push_str("\n\nCriteria:");
        for (key, value) in criteria.entries() {
            text.push_str(&format!("\n- {key}: {value}"));
        }
    }
    if !spec.violation_options.is_empty() {
        text.push_str("\n\nViolation options:");
        for option in &spec.violation_options {
            text.push_str(&format!("\n- {option}"));
        }
    }
    text.push_str(&format!("\n\nPrimitive: {}", spec.primitive.as_str()));
    text.push_str(&format!(
        "\n\nMinimum confidence: {:.2}",
        spec.min_confidence
    ));
    text
}

fn validate_model_text(spec: &RuleSpec) -> Result<(), String> {
    let body = render_instructions_from(&spec.instructions, &spec.axis_definitions, "{}");
    let criteria = spec.criteria.as_ref().map(Criteria::entries).unwrap_or(&[]);
    let mut parts: Vec<String> = vec![body.clone()];
    for (key, value) in criteria {
        parts.push(key.clone());
        parts.push(value.clone());
    }
    if count_sentences(&body) > 12
        || parts
            .iter()
            .any(|part| part.chars().count() > 600 || count_clause_markers(part) >= 2)
    {
        return Err(format!(
            "{}: use a single predicate without lists (600 chars, 12 sentences)",
            spec.id
        ));
    }
    for (_, option) in criteria {
        let clauses = split_clauses(option);
        if clauses.len() >= 3 && distinct_topics(&clauses) >= 3 {
            return Err(format!(
                "{}: split criteria into single predicates",
                spec.id
            ));
        }
    }
    for part in &parts {
        if !english_prose_ok(part) {
            return Err(format!(
                "{}: use English prose; quote short literal terms",
                spec.id
            ));
        }
    }
    Ok(())
}

fn count_sentences(body: &str) -> usize {
    let chars: Vec<char> = body.chars().collect();
    let is_punct = |ch: char| matches!(ch, '.' | '!' | '?' | '。' | '！' | '？');
    let is_cjk_punct = |ch: char| matches!(ch, '。' | '！' | '？');
    let mut count = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        if !is_punct(chars[index]) {
            index += 1;
            continue;
        }
        let run_start = index;
        while index < chars.len() && is_punct(chars[index]) {
            index += 1;
        }
        let followed_by_space_or_end = index >= chars.len() || chars[index].is_whitespace();
        if followed_by_space_or_end {
            count += 1;
        } else {
            let cjk_count = chars[run_start..index]
                .iter()
                .filter(|ch| is_cjk_punct(**ch))
                .count();
            count += cjk_count;
        }
    }
    count
}

fn count_clause_markers(part: &str) -> usize {
    let chars: Vec<char> = part.chars().collect();
    let mut count = 0usize;
    let mut index = 0usize;
    let starts_clause = |index: usize| index == 0 || chars[index - 1].is_whitespace();
    while index < chars.len() {
        let ch = chars[index];
        if matches!(ch, '①'..='⑳' | '•' | '●' | '▪') {
            count += 1;
            index += 1;
            continue;
        }
        if !starts_clause(index) {
            index += 1;
            continue;
        }
        let mut consumed = 0usize;
        // \(?[a-zA-Z]\)
        if ch == '(' {
            if index + 2 < chars.len()
                && chars[index + 1].is_ascii_alphabetic()
                && chars[index + 2] == ')'
            {
                consumed = 3;
            }
        } else if ch.is_ascii_alphabetic() && index + 1 < chars.len() && chars[index + 1] == ')' {
            consumed = 2;
        }
        if consumed == 0 {
            // \(?\d+[.)、](?!\d)
            let digits_start = if ch == '(' { index + 1 } else { index };
            let mut pos = digits_start;
            while pos < chars.len() && chars[pos].is_ascii_digit() {
                pos += 1;
            }
            if pos > digits_start
                && pos < chars.len()
                && matches!(chars[pos], '.' | ')' | '、')
                && (pos + 1 >= chars.len() || !chars[pos + 1].is_ascii_digit())
            {
                consumed = pos + 1 - index;
            }
        }
        if consumed == 0
            && matches!(ch, '-' | '*' | '+')
            && index + 1 < chars.len()
            && chars[index + 1].is_whitespace()
        {
            consumed = 2;
        }
        if consumed > 0 {
            count += 1;
            index += consumed;
        } else {
            index += 1;
        }
    }
    count
}

fn split_clauses(option: &str) -> Vec<String> {
    let chars: Vec<char> = option.chars().collect();
    let mut clauses = Vec::new();
    let mut current = String::new();
    let mut index = 0usize;
    let ascii_word_boundary = |index: usize, len: usize| -> bool {
        let before_ok =
            index == 0 || !(chars[index - 1].is_ascii_alphanumeric() || chars[index - 1] == '_');
        let after = index + len;
        let after_ok =
            after >= chars.len() || !(chars[after].is_ascii_alphanumeric() || chars[after] == '_');
        before_ok && after_ok
    };
    while index < chars.len() {
        let ch = chars[index];
        let mut matched_len = 0usize;
        if matches!(
            ch,
            ',' | '，' | '、' | ';' | '；' | '/' | '。' | '或' | '和'
        ) || ch == '.' && (index + 1 >= chars.len() || chars[index + 1].is_whitespace())
        {
            matched_len = 1;
        } else if (ch == 'a' || ch == 'A')
            && index + 3 <= chars.len()
            && chars[index + 1..index + 3]
                .iter()
                .collect::<String>()
                .eq_ignore_ascii_case("nd")
            && ascii_word_boundary(index, 3)
        {
            matched_len = 3;
        } else if (ch == 'o' || ch == 'O')
            && index + 2 <= chars.len()
            && (chars[index + 1] == 'r' || chars[index + 1] == 'R')
            && ascii_word_boundary(index, 2)
        {
            matched_len = 2;
        }
        if matched_len > 0 {
            clauses.push(std::mem::take(&mut current));
            index += matched_len;
        } else {
            current.push(ch);
            index += 1;
        }
    }
    clauses.push(current);
    clauses
}

fn distinct_topics(clauses: &[String]) -> usize {
    const TOPICS: &[(&[&str], &[&str])] = &[
        (&["title", "titles", "name", "naming"], &["标题", "命名"]),
        (&["field", "fields"], &["字段"]),
        (
            &["entity", "entities", "duplicate", "duplicates"],
            &["实体"],
        ),
        (&["backup", "backups", "recovery"], &["备份"]),
        (&["vault", "vaults", "account", "accounts"], &["账户"]),
        (&["permission", "permissions", "access"], &["权限"]),
        (&["cadence", "frequency"], &["周期"]),
        (&["status"], &["状态"]),
        (&["mode"], &["模式"]),
        (&["priority"], &["优先级"]),
    ];
    let mut matched: HashSet<usize> = HashSet::new();
    for clause in clauses {
        let low: String = clause.chars().map(|ch| ch.to_ascii_lowercase()).collect();
        for (topic_index, (words, chinese)) in TOPICS.iter().enumerate() {
            if matched.contains(&topic_index) {
                continue;
            }
            let ascii_hit = words.iter().any(|word| contains_ascii_word(&low, word));
            let chinese_hit = chinese.iter().any(|term| clause.contains(term));
            if ascii_hit || chinese_hit {
                matched.insert(topic_index);
            }
        }
    }
    matched.len()
}

fn contains_ascii_word(haystack_lower: &str, word: &str) -> bool {
    let bytes = haystack_lower.as_bytes();
    let word_bytes = word.as_bytes();
    if word_bytes.len() > bytes.len() {
        return false;
    }
    for start in 0..=bytes.len() - word_bytes.len() {
        if &bytes[start..start + word_bytes.len()] == word_bytes {
            let before_ok = start == 0 || !bytes[start - 1].is_ascii_alphabetic();
            let after = start + word_bytes.len();
            let after_ok = after >= bytes.len() || !bytes[after].is_ascii_alphabetic();
            if before_ok && after_ok {
                return true;
            }
        }
    }
    false
}

fn strip_short_literals(part: &str) -> String {
    let chars: Vec<char> = part.chars().collect();
    let mut out = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if matches!(ch, '`' | '"' | '\'') {
            let quote = ch;
            let mut end = index + 1;
            let mut valid = true;
            while end < chars.len() && end <= index + 12 {
                let inner = chars[end];
                if inner == quote {
                    break;
                }
                if inner == '\n'
                    || matches!(inner, '`' | '"' | '\'' | '。' | '！' | '？' | '；' | '，')
                {
                    valid = false;
                    break;
                }
                end += 1;
            }
            if valid && end < chars.len() && chars[end] == quote && end > index + 1 {
                index = end + 1;
                continue;
            }
        }
        if ch == '“' || ch == '‘' {
            let close = if ch == '“' { '”' } else { '’' };
            let mut end = index + 1;
            let mut valid = true;
            while end < chars.len() && end <= index + 12 {
                let inner = chars[end];
                if inner == close {
                    break;
                }
                if inner == '\n' || matches!(inner, '。' | '！' | '？' | '；' | '，') {
                    valid = false;
                    break;
                }
                end += 1;
            }
            if valid && end < chars.len() && chars[end] == close && end > index + 1 {
                index = end + 1;
                continue;
            }
        }
        out.push(ch);
        index += 1;
    }
    out
}

fn english_prose_ok(part: &str) -> bool {
    let prose = strip_short_literals(part);
    let any_non_ascii_alpha_in_prose = prose.chars().any(|ch| ch.is_alphabetic() && !ch.is_ascii());
    if any_non_ascii_alpha_in_prose {
        return false;
    }
    let non_ascii_alpha_total = part
        .chars()
        .filter(|ch| ch.is_alphabetic() && !ch.is_ascii())
        .count();
    if non_ascii_alpha_total > 24 {
        return false;
    }
    let has_ascii_alpha = prose.chars().any(|ch| ch.is_ascii_alphabetic());
    let any_alpha = part.chars().any(|ch| ch.is_alphabetic());
    !(!has_ascii_alpha && any_alpha)
}

/// Load and validate a rubric against `root` using today's UTC date.
pub fn load_rubric(root: &Path, rubric_path: Option<&Path>) -> Result<Rubric, String> {
    load_rubric_at(root, rubric_path, today_utc())
}

/// Deterministic-date variant used by validation tests.
pub fn load_rubric_at(
    root: &Path,
    rubric_path: Option<&Path>,
    today: Date,
) -> Result<Rubric, String> {
    rubric_in(&Scope::full(root)?, rubric_path, today)
}
pub fn rubric_in(scope: &Scope, rubric_path: Option<&Path>, today: Date) -> Result<Rubric, String> {
    let root = &scope.root;
    let path = match rubric_path {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => root.join(path),
        None => root.join(RUBRIC_RELATIVE),
    };
    let resolved = scope.resolve(&path)?;
    if scope.index.is_none() && !resolved.is_file() {
        return Err(format!("rubric_missing: {}", resolved.display()));
    }
    let raw = scope.read(&resolved)?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut rubric = parse_in(scope, raw, today)?;
    rubric.path = Some(resolved);
    Ok(rubric)
}

/// Parse and validate rubric YAML text against `root`, without reading a file.
pub fn parse_rubric_at(root: &Path, raw_text: &str, today: Date) -> Result<Rubric, String> {
    parse_in(&Scope::full(root)?, raw_text, today)
}
fn parse_in(root: &Scope, raw_text: &str, today: Date) -> Result<Rubric, String> {
    fn parse(text: &str) -> Result<RubricFile, String> {
        let raw: oneyaml::Value = oneyaml::from_str(text).map_err(|_| "invalid rubric YAML")?;
        let input: RubricFile =
            serde_json::from_value(serde_json::to_value(raw).map_err(|_| "invalid rubric")?)
                .map_err(|_| "invalid rubric fields (check selector, primitive and prefilter)")?;
        if input.schema_version != SCHEMA_VERSION {
            return Err("expected schema_version 1".into());
        }
        Ok(input)
    }
    let mut input = parse(raw_text)?;
    let mut digest = sha256_text(raw_text);
    let bases = input.extends.iter().cloned().collect();
    if let Some(path) = input.extends.take() {
        if !is_relative_selector_path(&path) || path.contains(':') {
            return Err("extends requires a repository-relative file".into());
        }
        let file = root.resolve(Path::new(&path))?;
        let base_text = root.read(&file).map_err(|_| "cannot read base rubric")?;
        let mut base = parse(&base_text)?;
        if base.extends.is_some() || base.rules.is_empty() {
            return Err("base rubric must contain rules and cannot extend another file".into());
        }
        digest = sha256_text(&format!("{}{}", sha256_text(&base_text), digest));
        for (id, bindings) in base.exemptions {
            let rule = base
                .rules
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or("unknown base exemption rule")?;
            rule.exemptions.extend(bindings);
        }
        base.rules.append(&mut input.rules);
        input.rules = base.rules;
    }
    if input.rules.is_empty() {
        return Err("expected nonempty rules".into());
    }
    for (id, bindings) in input.exemptions {
        let rule = input
            .rules
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or("unknown exemption rule")?;
        rule.exemptions.extend(bindings);
    }
    let mut ids = HashSet::new();
    let mut rules = vec![];
    for rule in input.rules {
        if !ids.insert(rule.id.clone()) {
            return Err("duplicate rule id".into());
        }
        rules.push(compile(root, rule, today)?);
    }
    Ok(Rubric {
        bases,
        schema_version: SCHEMA_VERSION,
        rules,
        path: None,
        sha256: digest,
    })
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub rubric: Option<PathBuf>,
    #[serde(default)]
    pub additional_rubrics: Vec<PathBuf>,
    pub golden_cases: PathBuf,
    #[serde(default)]
    pub source_locks: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub gate_facts: Vec<GateFacts>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GateFacts {
    pub rule_id: String,
    #[schemars(length(min = 1))]
    pub paths: Vec<String>,
    #[schemars(length(min = 1))]
    pub evidence: Vec<String>,
    #[schemars(length(min = 2, max = 5))]
    pub facts: Vec<String>,
}

impl Config {
    pub fn check_gates(&self, rules: &[RuleSpec]) -> Result<(), String> {
        if self
            .gate_facts
            .iter()
            .any(|g| !rules.iter().any(|r| r.id == g.rule_id))
        {
            return Err("unknown gate rule".into());
        }
        Ok(())
    }
    pub fn context(&self, id: &str, path: &str) -> Result<String, String> {
        let mut facts = vec![];
        for g in &self.gate_facts {
            if g.rule_id == id
                && g.paths.iter().any(|p| {
                    globset::GlobBuilder::new(p)
                        .literal_separator(true)
                        .build()
                        .unwrap()
                        .compile_matcher()
                        .is_match(path)
                })
            {
                facts.extend(&g.facts);
            }
        }
        if facts.len() > 5 {
            return Err("overlapping gates exceed five facts".into());
        }
        if facts.is_empty() {
            return Ok(String::new());
        }
        Ok(format!("Repository checks: {}\n", json!(facts)))
    }
}

pub fn load_config(root: &Path) -> Result<Config, String> {
    config_in(&Scope::full(root)?)
}
pub fn config_in(scope: &Scope) -> Result<Config, String> {
    let path = scope.resolve(Path::new("truing.yaml"))?;
    let raw = scope
        .read(&path)
        .map_err(|_| "cannot read required truing.yaml")?;
    let config: Config =
        oneyaml::from_str(&raw).map_err(|_| "invalid truing.yaml (golden_cases is required)")?;
    if config.schema_version != SCHEMA_VERSION
        || config
            .rubric
            .iter()
            .chain(&config.additional_rubrics)
            .chain([&config.golden_cases])
            .any(|p| {
                !is_relative_selector_path(&p.to_string_lossy())
                    || p.to_string_lossy().contains(':')
            })
    {
        return Err("invalid version or project-relative path".into());
    }
    let invalid = |p: &str| {
        !is_relative_selector_path(p)
            || p.contains([':', '\\'])
            || p.split('/').any(|s| s.is_empty() || s == ".")
            || extract::denylist_reason(p).is_some()
    };
    if config
        .source_locks
        .iter()
        .any(|(p, d)| invalid(p) || !is_lower_hex_sha(d))
    {
        return Err("invalid source lock path or SHA-256".into());
    }
    for gate in &config.gate_facts {
        if gate.paths.is_empty()
            || gate.paths.iter().any(|p| {
                invalid(p)
                    || globset::GlobBuilder::new(p)
                        .literal_separator(true)
                        .build()
                        .is_err()
            })
            || !(2..=5).contains(&gate.facts.len())
            || gate
                .facts
                .iter()
                .any(|s| s.trim().is_empty() || prescan_text(s).is_err())
            || gate.evidence.is_empty()
            || gate
                .evidence
                .iter()
                .any(|p| invalid(p) || !scope.regular(Path::new(p)))
        {
            return Err("invalid gate facts or missing regular evidence file".into());
        }
    }
    Ok(config)
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GoldenCase {
    pub rule_id: String,
    pub expected_violation: bool,
    #[serde(default)]
    pub boundary: bool,
    pub state: String,
}

pub fn load_golden(
    root: &Path,
    path: &Path,
    rules: &[RuleSpec],
) -> Result<Vec<GoldenCase>, String> {
    golden_in(&Scope::full(root)?, path, rules)
}
pub fn golden_in(
    scope: &Scope,
    path: &Path,
    rules: &[RuleSpec],
) -> Result<Vec<GoldenCase>, String> {
    let root = &scope.root;
    let file = scope.resolve(path)?;
    if scope.index.is_none()
        && path
            .ancestors()
            .any(|part| extract::is_reparse_or_symlink(&root.join(part)))
    {
        return Err("golden_cases must not traverse links".into());
    }
    let data = scope.read(&file).map_err(|_| "cannot read golden_cases")?;
    let cases: Vec<GoldenCase> = serde_json::from_str(&data)
        .map_err(|e| format!("invalid golden_cases JSON at line {}", e.line()))?;
    let mut coverage = std::collections::HashMap::new();
    for rule in rules {
        if coverage.insert(rule.id.as_str(), [false; 2]).is_some() {
            return Err(format!("duplicate rule across rubrics: {}", rule.id));
        }
    }
    for (index, case) in cases.iter().enumerate() {
        let Some(pair) = coverage.get_mut(case.rule_id.as_str()) else {
            return Err(format!("unknown rule in golden case {}", index + 1));
        };
        if case.state.trim().is_empty() || prescan_text(&case.state).is_err() {
            return Err(format!("empty or protected golden case {}", index + 1));
        }
        pair[case.expected_violation as usize] = true;
    }
    for rule in rules {
        if coverage[rule.id.as_str()] != [true; 2] {
            return Err(format!(
                "{} requires pass and violation golden cases",
                rule.id
            ));
        }
    }
    Ok(cases)
}
