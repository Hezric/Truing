use crate::{Extractor, Rule, Slice};
use oneyaml::{Document, NodeRef};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Component, Path, PathBuf};

// ---------------------------------------------------------------------------
// Deterministic Tier 1 note-fact prefilter.
// ---------------------------------------------------------------------------

fn ascii_lower(ch: char) -> char {
    if ch.is_ascii_uppercase() {
        ch.to_ascii_lowercase()
    } else {
        ch
    }
}

fn chars_starts_with_ci(chars: &[char], start: usize, pattern: &str) -> bool {
    for (index, expected) in (start..).zip(pattern.chars()) {
        if index >= chars.len() || ascii_lower(chars[index]) != ascii_lower(expected) {
            return false;
        }
    }
    true
}

fn starts_with_any(chars: &[char], start: usize, patterns: &[&str]) -> bool {
    patterns
        .iter()
        .any(|pattern| chars_starts_with_ci(chars, start, pattern))
}

fn note_fact_version_at(chars: &[char], index: usize) -> bool {
    // Lookbehinds: (?<!第)(?<!第 )(?<!IEEE )(?<!IEEE  )(?<!\d)
    if index > 0 && chars[index - 1].is_ascii_digit() {
        return false;
    }
    let mut prefix = String::new();
    for offset in 1..=7 {
        if index < offset {
            break;
        }
        prefix.insert(0, ascii_lower(chars[index - offset]));
    }
    let low = prefix.to_ascii_lowercase();
    if low.ends_with('第') || low.ends_with("第 ") {
        return false;
    }
    if low.ends_with("ieee ") || low.ends_with("ieee  ") {
        return false;
    }
    let mut pos = index;
    if pos < chars.len() && ascii_lower(chars[pos]) == 'v' {
        pos += 1;
    }
    let digits_start = pos;
    while pos < chars.len() && chars[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == digits_start || pos >= chars.len() || chars[pos] != '.' {
        return false;
    }
    pos += 1;
    let fraction_start = pos;
    while pos < chars.len() && chars[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == fraction_start {
        return false;
    }
    loop {
        if pos < chars.len() && chars[pos] == '.' {
            let mut next = pos + 1;
            let group_start = next;
            while next < chars.len() && chars[next].is_ascii_digit() {
                next += 1;
            }
            if next == group_start {
                break;
            }
            pos = next;
        } else {
            break;
        }
    }
    !(pos < chars.len() && chars[pos].is_ascii_alphanumeric())
}

fn note_fact_hex64_at(chars: &[char], index: usize) -> bool {
    if index + 64 > chars.len() {
        return false;
    }
    chars[index..index + 64]
        .iter()
        .all(|ch| ch.is_ascii_hexdigit())
}

fn note_fact_build_at(chars: &[char], index: usize) -> bool {
    if index > 0 && chars[index - 1].is_ascii_alphanumeric() {
        return false;
    }
    if index + 1 >= chars.len() || ascii_lower(chars[index]) != 'b' {
        return false;
    }
    let mut pos = index + 1;
    let digits_start = pos;
    while pos < chars.len() && chars[pos].is_ascii_digit() {
        pos += 1;
    }
    let count = pos - digits_start;
    if !(4..=6).contains(&count) {
        return false;
    }
    !(pos < chars.len() && chars[pos].is_ascii_alphanumeric())
}

fn note_fact_keyword_version_at(chars: &[char], index: usize) -> bool {
    let mut pos = index;
    let matched = if starts_with_any(chars, index, &["版本"]) {
        pos += "版本".chars().count();
        true
    } else if starts_with_any(chars, index, &["构建号"]) {
        pos += "构建号".chars().count();
        true
    } else if starts_with_any(chars, index, &["version_code"]) {
        pos += "version_code".chars().count();
        true
    } else if starts_with_any(chars, index, &["versioncode"]) {
        pos += "versioncode".chars().count();
        true
    } else if starts_with_any(chars, index, &["version"]) {
        pos += "version".chars().count();
        true
    } else if starts_with_any(chars, index, &["build"]) {
        pos += "build".chars().count();
        true
    } else {
        false
    };
    if !matched {
        return false;
    }
    while pos < chars.len() && chars[pos].is_whitespace() {
        pos += 1;
    }
    if pos < chars.len() && matches!(chars[pos], ':' | '：' | '=' | '#') {
        pos += 1;
        while pos < chars.len() && chars[pos].is_whitespace() {
            pos += 1;
        }
    }
    if pos < chars.len() && matches!(ascii_lower(chars[pos]), 'v' | 'b') {
        pos += 1;
    }
    pos < chars.len() && chars[pos].is_ascii_digit()
}

fn note_fact_word_at(chars: &[char], index: usize) -> bool {
    for word in ["lifetime", "paid", "subscription", "perpetual_purchase"] {
        if chars_starts_with_ci(chars, index, word) {
            let before_ok = index == 0
                || !(chars[index - 1].is_ascii_alphanumeric() || chars[index - 1] == '_');
            let after = index + word.chars().count();
            let after_ok = after >= chars.len()
                || !(chars[after].is_ascii_alphanumeric() || chars[after] == '_');
            if before_ok && after_ok {
                return true;
            }
        }
    }
    false
}

/// Tier 1 deterministic note-fact matcher (ported from the reference rubric
/// prefilter). A `true` result means the text is a factual note and can be
/// filtered without any model call.
pub fn note_fact(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    for (index, _) in chars.iter().enumerate() {
        // [a-z][a-z0-9+.-]*://
        if chars[index].is_ascii_alphabetic() {
            let mut pos = index + 1;
            while pos < chars.len()
                && (chars[pos].is_ascii_alphanumeric() || matches!(chars[pos], '+' | '.' | '-'))
            {
                pos += 1;
            }
            if pos + 2 < chars.len()
                && chars[pos] == ':'
                && chars[pos + 1] == '/'
                && chars[pos + 2] == '/'
            {
                return true;
            }
        }
        if starts_with_any(&chars, index, &["www."]) {
            return true;
        }
        if starts_with_any(&chars, index, &["sha256"])
            || starts_with_any(&chars, index, &["sha-256"])
            || starts_with_any(&chars, index, &["sha_256"])
            || starts_with_any(&chars, index, &["sha 256"])
        {
            return true;
        }
        if note_fact_hex64_at(&chars, index) {
            return true;
        }
        if note_fact_version_at(&chars, index) {
            return true;
        }
        if note_fact_build_at(&chars, index) {
            return true;
        }
        if note_fact_keyword_version_at(&chars, index) {
            return true;
        }
        for keyword in ["永久", "终身", "会员", "付费", "订阅制", "买断"] {
            if chars_starts_with_ci(&chars, index, keyword) {
                return true;
            }
        }
        if note_fact_word_at(&chars, index) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Privacy boundary: denylist, real-secret pre-scan, repository resolution.
// ---------------------------------------------------------------------------

const BLOCKED_BASENAMES: &[&str] = &["secrets.yaml", ".env"];
const BLOCKED_SUFFIXES: &[&str] = &[".pem", ".key", ".kdbx"];
const BLOCKED_PREFIXES: &[&str] = &["id_ed25519", "id_rsa", "id_ecdsa", "id_dsa"];

fn is_onedrive_directory_name(low: &str) -> bool {
    low == "onedrive" || low.starts_with("onedrive -")
}

fn name_reason(name: &str) -> Option<&'static str> {
    let low = name.to_ascii_lowercase();
    if BLOCKED_BASENAMES.contains(&low.as_str()) || low.starts_with(".env.") {
        return Some("denylisted_credential_file");
    }
    if BLOCKED_SUFFIXES.iter().any(|suffix| low.ends_with(suffix)) {
        return Some("denylisted_key_or_vault");
    }
    if BLOCKED_PREFIXES
        .iter()
        .any(|prefix| low.starts_with(prefix))
    {
        return Some("denylisted_ssh_key");
    }
    None
}

/// Return a hard-block reason for credential files and protected system zones.
pub fn denylist_reason(path: &str) -> Option<&'static str> {
    let raw = path.replace('\\', "/");
    if raw.starts_with("//") {
        return Some("denylisted_nas_share");
    }
    let mut inventory = false;
    for part in raw
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        let low = part.to_ascii_lowercase();
        if inventory && low == "access" {
            return Some("protected_access");
        }
        inventory = low == "inventory";
        if low == ".git" {
            return Some("denylisted_git");
        }
        if is_onedrive_directory_name(&low) {
            return Some("denylisted_onedrive");
        }
        if let Some(reason) = name_reason(part) {
            return Some(reason);
        }
    }
    None
}

fn lexical_clean(path: &Path) -> PathBuf {
    let mut cleaned = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !cleaned.pop() {
                    cleaned.push("..");
                }
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    if cleaned.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        cleaned
    }
}

fn absolute_path(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(lexical_clean(path))
    } else {
        let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
        Ok(lexical_clean(&cwd.join(path)))
    }
}

fn path_text_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw).to_string();
    if cfg!(windows) {
        raw.to_ascii_lowercase()
    } else {
        raw
    }
}

pub(crate) fn path_contains(root: &Path, candidate: &Path) -> bool {
    if candidate == root {
        return true;
    }
    if !cfg!(windows) {
        return candidate.starts_with(root);
    }
    let root_text = path_text_key(root);
    let cand_text = path_text_key(candidate);
    if cand_text == root_text {
        return true;
    }
    let prefix = if root_text.ends_with('/') {
        root_text
    } else {
        format!("{root_text}/")
    };
    cand_text.starts_with(&prefix)
}

fn resolve_existing(path: &Path) -> Result<PathBuf, String> {
    match fs::canonicalize(path) {
        Ok(resolved) => Ok(resolved),
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.to_string()),
        Err(_) => {
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
                && let Ok(parent_resolved) = fs::canonicalize(parent)
            {
                return Ok(parent_resolved.join(name));
            }
            Ok(path.to_path_buf())
        }
    }
}

fn deny_display(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = raw.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = raw.strip_prefix("//?/") {
        rest.to_string()
    } else {
        raw
    }
}

/// Validate and resolve a repository root without crossing privacy boundaries.
pub fn safe_root(root: &Path) -> Result<PathBuf, String> {
    let absolute = absolute_path(root)?;
    if let Some(reason) = denylist_reason(&deny_display(&absolute)) {
        return Err(reason.to_string());
    }
    if !absolute.is_dir() {
        return Err(format!("root_missing: {}", root.display()));
    }
    let resolved = fs::canonicalize(&absolute).map_err(|error| error.to_string())?;
    if let Some(reason) = denylist_reason(&deny_display(&resolved)) {
        return Err(reason.to_string());
    }
    Ok(resolved)
}

/// Resolve a candidate path inside `root`, blocking traversal, symlink/junction
/// escapes and denylisted credential or protected directories.
pub fn resolve_repo_file(root: &Path, candidate: &Path) -> Result<PathBuf, String> {
    let root_abs = absolute_path(root)?;
    let candidate_abs = if candidate.is_absolute() {
        lexical_clean(candidate)
    } else {
        lexical_clean(&root_abs.join(candidate))
    };
    if !path_contains(&root_abs, &candidate_abs) {
        return Err("path_escape".to_string());
    }
    if let Some(reason) = denylist_reason(&deny_display(&candidate_abs)) {
        return Err(reason.to_string());
    }
    let resolved_root = resolve_existing(&root_abs)?;
    let resolved = resolve_existing(&candidate_abs)?;
    if let Some(reason) = denylist_reason(&deny_display(&resolved)) {
        return Err(reason.to_string());
    }
    if !path_contains(&resolved_root, &resolved) {
        return Err("path_escape".to_string());
    }
    if resolved.exists() && !resolved.is_file() && !resolved.is_dir() {
        return Err("non_regular_file".to_string());
    }
    Ok(resolved)
}

fn looks_placeholder(value: &str) -> bool {
    let trimmed = value.trim();
    let low = trimmed.to_ascii_lowercase();
    if low.is_empty() || matches!(low.as_str(), "null" | "none" | "~" | "true" | "false") {
        return true;
    }
    for prefix in ["bw:", "${", "{{", "<", "__", "***", "your_", "your-"] {
        if low.starts_with(prefix) {
            return true;
        }
    }
    if low.contains("${") || low.contains("{{") || low.contains("}}") {
        return true;
    }
    if let Some(rest) = low.strip_prefix('$')
        && is_env_reference(rest)
    {
        return true;
    }
    if low.len() >= 3
        && low.starts_with('%')
        && low.ends_with('%')
        && is_env_reference(&low[1..low.len() - 1])
    {
        return true;
    }
    if trimmed.contains('_')
        && !trimmed.is_empty()
        && trimmed.chars().next().unwrap().is_ascii_uppercase()
        && trimmed.len() >= 5
        && trimmed
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
    {
        return true;
    }
    const PLACEHOLDER_WORDS: &[&str] = &[
        "placeholder",
        "changeme",
        "change_me",
        "change-me",
        "redacted",
        "example",
        "sample",
        "dummy",
        "not-a-secret",
        "not_a_secret",
        "replace_me",
        "replace-me",
        "insert_",
        "todo",
    ];
    PLACEHOLDER_WORDS.iter().any(|word| low.contains(word))
}

fn is_env_reference(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

fn looks_like_secret_value(value: &str, quoted: bool) -> bool {
    if looks_placeholder(value) {
        return false;
    }
    let minimum = if quoted { 6 } else { 8 };
    if value.chars().count() < minimum || !value.chars().any(|ch| ch.is_alphanumeric()) {
        return false;
    }
    if !quoted
        && value
            .chars()
            .any(|ch| matches!(ch, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'))
    {
        return false;
    }
    let identifier_like = {
        let mut chars = value.chars();
        match chars.next() {
            Some(first) if first.is_ascii_alphabetic() || first == '_' => {
                chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
            }
            _ => false,
        }
    };
    if identifier_like {
        return value.chars().any(|ch| ch.is_ascii_digit());
    }
    if value.chars().all(|ch| ch.is_alphabetic()) {
        return false;
    }
    value.chars().any(|ch| ch.is_ascii_digit())
        || value.chars().any(|ch| "-_+/=.:@!?#$%^&*~".contains(ch))
}

fn is_high_entropy_literal(token: &str) -> bool {
    let len = token.chars().count();
    if !(16..=128).contains(&len) || looks_placeholder(token) {
        return false;
    }
    if len == 64 && token.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return false;
    }
    if !token.chars().any(|ch| ch.is_ascii_uppercase())
        || !token.chars().any(|ch| ch.is_ascii_lowercase())
    {
        return false;
    }
    if token.chars().filter(|ch| ch.is_ascii_digit()).count() < 2 {
        return false;
    }
    let mut counts: Vec<(char, usize)> = Vec::new();
    for ch in token.chars() {
        if let Some((_, count)) = counts.iter_mut().find(|(c, _)| *c == ch) {
            *count += 1;
        } else {
            counts.push((ch, 1));
        }
    }
    if counts.len() as f64 / (len as f64) < 0.78 {
        return false;
    }
    let mut entropy = 0.0f64;
    for (_, count) in &counts {
        let probability = *count as f64 / len as f64;
        entropy -= probability * probability.log2();
    }
    entropy >= 3.8
}

fn secret_token_match(text: &str) -> bool {
    fn word_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }
    fn token_run(rest: &str, prefix: &str, min_after: usize, extra: impl Fn(u8) -> bool) -> bool {
        if !rest.starts_with(prefix) {
            return false;
        }
        let bytes = rest.as_bytes();
        let mut index = prefix.len();
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || extra(bytes[index])) {
            index += 1;
        }
        if index < prefix.len() + min_after {
            return false;
        }
        let mut end = index;
        while end > prefix.len() && !word_byte(bytes[end - 1]) {
            end -= 1;
        }
        if end < prefix.len() + min_after {
            return false;
        }
        end == bytes.len() || !word_byte(bytes[end])
    }
    let bytes = text.as_bytes();
    for index in 0..bytes.len() {
        if !text.is_char_boundary(index) {
            continue;
        }
        let before_ok = index == 0 || !word_byte(bytes[index - 1]);
        if !before_ok {
            continue;
        }
        let rest = &text[index..];
        if token_run(rest, "ghp_", 20, |_| false)
            || token_run(rest, "github_pat_", 20, |byte| byte == b'_')
            || token_run(rest, "sk-", 16, |byte| byte == b'_' || byte == b'-')
            || token_run(rest, "AKIA", 16, |_| false)
        {
            return true;
        }
        if rest.starts_with("xox") && rest.len() >= 5 {
            let bytes = rest.as_bytes();
            if matches!(bytes[3], b'b' | b'a' | b'p' | b'r' | b's')
                && bytes[4] == b'-'
                && token_run(rest, &rest[..5], 10, |byte| byte == b'-')
            {
                return true;
            }
        }
        if rest.starts_with("eyJ") {
            let first_end = segment_end(rest);
            if first_end >= 3 + 10
                && rest.as_bytes().get(first_end) == Some(&b'.')
                && rest[first_end + 1..].starts_with("eyJ")
            {
                let second_rest = &rest[first_end + 1..];
                let second_end = segment_end(second_rest);
                if second_end >= 3 + 10 && second_rest.as_bytes().get(second_end) == Some(&b'.') {
                    let third_rest = &second_rest[second_end + 1..];
                    let third_end = segment_end(third_rest);
                    if third_end >= 10
                        && (third_end == third_rest.len()
                            || !word_byte(third_rest.as_bytes()[third_end]))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn segment_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len()
        && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_' || bytes[index] == b'-')
    {
        index += 1;
    }
    index
}

fn matches_secret_key_name(run: &str) -> bool {
    let low = run.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "password",
        "passwd",
        "pwd",
        "passphrase",
        "privatekey",
        "private_key",
        "private-key",
        "private.key",
        "apikey",
        "api_key",
        "api-key",
        "api.key",
        "accesskey",
        "access_key",
        "access-key",
        "access.key",
        "secretkey",
        "secret_key",
        "secret-key",
        "secret.key",
        "clientsecret",
        "client_secret",
        "client-secret",
        "client.secret",
        "consumersecret",
        "consumer_secret",
        "consumer-secret",
        "consumer.secret",
        "authtoken",
        "auth_token",
        "auth-token",
        "auth.token",
        "accesstoken",
        "access_token",
        "access-token",
        "access.token",
        "refreshtoken",
        "refresh_token",
        "refresh-token",
        "refresh.token",
        "idtoken",
        "id_token",
        "id-token",
        "id.token",
        "sessiontoken",
        "session_token",
        "session-token",
        "session.token",
        "token",
        "secret",
        "cookie",
        "credential",
        "credentials",
        "sessionid",
        "session_id",
        "session-id",
        "session.id",
        "bearer",
        "authorization",
    ];
    for keyword in KEYWORDS {
        if low.ends_with(keyword) && prefix_segments_ok(&low[..low.len() - keyword.len()]) {
            return true;
        }
    }
    false
}

fn prefix_segments_ok(prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    let bytes = prefix.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric()) {
            index += 1;
        }
        if index == start || index >= bytes.len() || !matches!(bytes[index], b'.' | b'_' | b'-') {
            return false;
        }
        index += 1;
    }
    true
}

fn scan_secret_assignments(text: &str) -> bool {
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let chars: Vec<char> = line.chars().collect();
        let mut index = 0usize;
        while index < chars.len() {
            let prev_ok = index == 0
                || chars[index - 1].is_whitespace()
                || matches!(chars[index - 1], '{' | ',' | '.' | '(');
            if !prev_ok {
                index += 1;
                continue;
            }
            let mut pos = index;
            if pos < chars.len() && (chars[pos] == '"' || chars[pos] == '\'') {
                pos += 1;
            }
            let key_start = pos;
            while pos < chars.len()
                && (chars[pos].is_ascii_alphanumeric() || matches!(chars[pos], '.' | '_' | '-'))
            {
                pos += 1;
            }
            if pos == key_start {
                index += 1;
                continue;
            }
            let key: String = chars[key_start..pos].iter().collect();
            if pos < chars.len() && (chars[pos] == '"' || chars[pos] == '\'') {
                pos += 1;
            }
            let mut sep = pos;
            while sep < chars.len() && chars[sep].is_whitespace() {
                sep += 1;
            }
            let has_sep = sep < chars.len() && (chars[sep] == ':' || chars[sep] == '=');
            if !has_sep || !matches_secret_key_name(&key) {
                index += 1;
                continue;
            }
            sep += 1;
            while sep < chars.len() && chars[sep].is_whitespace() {
                sep += 1;
            }
            if sep >= chars.len() {
                index = pos.max(index + 1);
                continue;
            }
            let quote = chars[sep];
            if quote == '"' || quote == '\'' {
                let mut end = sep + 1;
                while end < chars.len() && chars[end] != quote {
                    end += 1;
                }
                if end < chars.len() {
                    let value: String = chars[sep + 1..end].iter().collect();
                    if looks_like_secret_value(value.trim(), true) {
                        return true;
                    }
                }
            } else {
                let mut end = sep;
                while end < chars.len()
                    && !chars[end].is_whitespace()
                    && !matches!(chars[end], ',' | ';' | '#' | '}' | ']' | '"' | '\'')
                {
                    end += 1;
                }
                if end > sep {
                    let value: String = chars[sep..end].iter().collect();
                    if looks_like_secret_value(value.trim(), false) {
                        return true;
                    }
                }
            }
            index = pos.max(index + 1);
        }
    }
    false
}

/// Deterministic pre-scan for real credentials before any slice reaches a model.
pub fn scan_real_secret(text: &str) -> Option<&'static str> {
    // PEM private key header.
    let mut search_from = 0usize;
    while let Some(relative) = text[search_from..].find("-----BEGIN ") {
        let start = search_from + relative + "-----BEGIN ".len();
        if let Some(end_relative) = text[start..].find("PRIVATE KEY-----") {
            let middle = &text[start..start + end_relative];
            let mut valid = true;
            let mut cursor = 0usize;
            while cursor < middle.len() {
                let rest = &middle[cursor..];
                let mut consumed = 0usize;
                if rest.starts_with(' ') {
                    cursor += 1;
                    continue;
                }
                for ch in rest.chars() {
                    if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
                        consumed += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if consumed == 0 {
                    valid = false;
                    break;
                }
                cursor += consumed;
                if middle[cursor..].starts_with(' ') {
                    cursor += 1;
                } else {
                    valid = false;
                    break;
                }
            }
            if valid {
                return Some("secret_prescan_pem");
            }
        }
        search_from = start;
        if search_from >= text.len() {
            break;
        }
    }

    // URL credentials: ://[user]:[password]@
    let mut search = 0usize;
    while let Some(relative) = text[search..].find("://") {
        let start = search + relative + 3;
        let mut cursor = start;
        let mut user_len = 0usize;
        let mut found_colon = false;
        while cursor < text.len() {
            let ch = text[cursor..].chars().next().unwrap();
            if ch == ':' {
                found_colon = true;
                cursor += 1;
                break;
            }
            if ch == '/' || ch == '@' || ch.is_whitespace() {
                break;
            }
            user_len += 1;
            if user_len > 64 {
                break;
            }
            cursor += ch.len_utf8();
        }
        if found_colon && (1..=64).contains(&user_len) {
            let mut pass_len = 0usize;
            let mut pass_cursor = cursor;
            while pass_cursor < text.len() {
                let ch = text[pass_cursor..].chars().next().unwrap();
                if ch == '@' {
                    if (1..=128).contains(&pass_len) {
                        return Some("secret_prescan_url_credentials");
                    }
                    break;
                }
                if ch == '/' || ch.is_whitespace() {
                    break;
                }
                pass_len += 1;
                if pass_len > 128 {
                    break;
                }
                pass_cursor += ch.len_utf8();
            }
        }
        search = start;
    }

    // URL query token.
    for (index, ch) in text.char_indices() {
        if ch != '?' && ch != '&' {
            continue;
        }
        let rest = &text[index + 1..];
        let low = rest.to_ascii_lowercase();
        let mut matched = None;
        for key in ["access_token=", "api_key=", "token=", "key="] {
            if low.starts_with(key) {
                matched = Some(key.len());
                break;
            }
        }
        if let Some(length) = matched {
            let value = &rest[length..];
            if value.starts_with("${") || value.starts_with('<') || value.starts_with("__") {
                continue;
            }
            let count = value
                .chars()
                .take_while(|c| {
                    !matches!(c, '&' | '"' | '\'' | '<' | '>' | ' ' | '\t' | '\r' | '\n')
                })
                .count();
            if count >= 8 {
                return Some("secret_prescan_url_token");
            }
        }
    }

    if secret_token_match(text) {
        return Some("secret_prescan_token");
    }
    if scan_secret_assignments(text) {
        return Some("secret_prescan_assignment");
    }

    // High entropy alphanumeric tokens with ASCII word-ish boundaries.
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index].is_ascii_alphanumeric() {
            let start = index;
            while index < chars.len() && chars[index].is_ascii_alphanumeric() {
                index += 1;
            }
            let left_ok = start == 0
                || !(chars[start - 1].is_ascii_alphanumeric()
                    || chars[start - 1] == '_'
                    || chars[start - 1] == '-');
            let right_ok = index >= chars.len()
                || !(chars[index].is_ascii_alphanumeric()
                    || chars[index] == '_'
                    || chars[index] == '-');
            if left_ok && right_ok && (16..=128).contains(&(index - start)) {
                let token: String = chars[start..index].iter().collect();
                const STYLE: &str = "<w:tblStyle w:val=\"";
                // Word's built-in Grid Table 4 theme accents are public identifiers.
                if matches!(
                    token.strip_prefix("GridTable4Accent"),
                    Some("1" | "2" | "3" | "4" | "5" | "6")
                ) && chars[..start]
                    .iter()
                    .rev()
                    .copied()
                    .take(STYLE.len())
                    .eq(STYLE.chars().rev())
                    && chars.get(index) == Some(&'"')
                {
                    continue;
                }
                if is_high_entropy_literal(&token) {
                    return Some("secret_prescan_high_entropy");
                }
            }
        } else {
            index += 1;
        }
    }
    None
}

/// Run the real-secret pre-scan on a text, returning an error reason on a hit.
pub fn prescan_text(text: &str) -> Result<(), String> {
    if let Some(reason) = scan_real_secret(text) {
        return Err(reason.to_string());
    }
    Ok(())
}

/// Run the recursive real-secret pre-scan on a parsed YAML/JSON value.
pub fn prescan_value(value: &Value) -> Result<(), String> {
    match value {
        Value::Object(entries) => {
            for (key, item) in entries {
                prescan_text(key)?;
                prescan_value(item)?;
            }
            prescan_text(&value.to_string())
        }
        Value::Array(items) => {
            for item in items {
                prescan_value(item)?;
            }
            prescan_text(&value.to_string())
        }
        Value::String(text) => prescan_text(text),
        other => prescan_text(&other.to_string()),
    }
}
pub fn sha256_text(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

// ---------------------------------------------------------------------------
// Extraction modes, secondary slicing and repository traversal.
// ---------------------------------------------------------------------------

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ExtractKind {
    WholeFile,
    JsonFields,
    StructuredItems,
    NoteFactResidual,
    MarkdownItems,
    MarkdownSections,
    MarkdownOverview,
    Frontmatter,
}

impl ExtractKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::JsonFields => "json_fields",
            Self::WholeFile => "whole_file",
            Self::StructuredItems => "structured_items",
            Self::NoteFactResidual => "note_fact_residual",
            Self::MarkdownItems => "markdown_items",
            Self::MarkdownOverview => "markdown_overview",
            Self::MarkdownSections => "markdown_sections",
            Self::Frontmatter => "frontmatter",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub path: String,
    pub line: usize,
    pub end_line: usize,
    pub state: String,
    pub item_key: String,
    // Auxiliary evidence must not trigger a factual-note skip.
    pub(crate) prefilter_start: usize,
    pub sha256: String,
}

impl From<Piece> for Slice {
    fn from(piece: Piece) -> Self {
        Slice {
            path: piece.path,
            line: piece.line,
            state: piece.state,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedPath {
    pub line: Option<usize>,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExtractStats {
    pub blocked: usize,
    pub blocked_paths: Vec<BlockedPath>,
    pub parse_errors: usize,
    pub files_seen: usize,
    pub excluded: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChunk {
    pub content: String,
    pub start_line: usize,
    pub end_line: usize,
}

fn is_cjk_char(ch: char) -> bool {
    let code = ch as u32;
    (0x2E80..=0x9FFF).contains(&code)
        || (0xAC00..=0xD7AF).contains(&code)
        || (0xF900..=0xFAFF).contains(&code)
        || (0xFE30..=0xFE4F).contains(&code)
        || (0xFF00..=0xFFEF).contains(&code)
        || (0x20000..=0x2FA1F).contains(&code)
}

pub fn estimate_tokens(text: &str) -> f64 {
    let mut cjk = 0usize;
    let mut whitespace = 0usize;
    let mut other = 0usize;
    for ch in text.chars() {
        if is_cjk_char(ch) {
            cjk += 1;
        } else if ch.is_whitespace() {
            whitespace += 1;
        } else {
            other += 1;
        }
    }
    cjk as f64 * 1.0 + other as f64 * 0.4 + whitespace as f64 * 0.1
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn split_long_line(line: &str, max_chars: usize) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= max_chars {
        return vec![line.to_string()];
    }
    let mut pieces = Vec::new();
    let mut remaining = chars.as_slice();
    const BREAK_CHARS: &[char] = &['。', '！', '？', '；', '，', '、', '.', '!', '?', ';', ','];
    while remaining.len() > max_chars {
        let window = &remaining[..max_chars];
        let cut = window
            .iter()
            .rposition(|ch| BREAK_CHARS.contains(ch))
            .map(|position| position + 1)
            .filter(|position| *position >= max_chars / 2)
            .unwrap_or(max_chars);
        pieces.push(remaining[..cut].iter().collect());
        remaining = &remaining[cut..];
    }
    if !remaining.is_empty() {
        pieces.push(remaining.iter().collect());
    }
    pieces
}

pub fn chunk_text_with_lines(text: &str, max_chars: usize, line_offset: usize) -> Vec<TextChunk> {
    let limit = max_chars.max(1);
    let mut chunks = Vec::new();
    let mut current: Option<TextChunk> = None;
    let mut length = 0;
    for (index, line) in text.lines().enumerate() {
        let number = line_offset + index + 1;
        let len = char_len(line);
        // A paragraph is an independent cache unit, even when two fit the budget.
        if line.trim().is_empty() || length + 1 + len > limit {
            chunks.extend(current.take());
            length = 0;
        }
        if line.trim().is_empty() {
            continue;
        }
        if len > limit {
            for content in split_long_line(line, limit) {
                if !content.trim().is_empty() {
                    chunks.push(TextChunk {
                        content,
                        start_line: number,
                        end_line: number,
                    });
                }
            }
        } else if let Some(chunk) = current.as_mut() {
            chunk.content.push('\n');
            chunk.content.push_str(line);
            chunk.end_line = number;
            length += len + 1;
        } else {
            current = Some(TextChunk {
                content: line.into(),
                start_line: number,
                end_line: number,
            });
            length = len;
        }
    }
    chunks.extend(current);
    chunks
}

#[derive(Debug, Clone)]
struct Part {
    line: usize,
    key: String,
    body: String,
}

fn children(node: NodeRef<'_>) -> Vec<(String, usize, NodeRef<'_>)> {
    if let Some(map) = node.as_mapping() {
        map.iter()
            .map(|(k, v)| {
                (
                    k.as_str().unwrap_or_else(|| k.text()).into_owned(),
                    k.span().start,
                    v,
                )
            })
            .collect()
    } else if let Some(seq) = node.as_sequence() {
        seq.iter()
            .map(|v| {
                let key = ["id", "key", "name"]
                    .into_iter()
                    .find_map(|k| v.get(k).and_then(|x| x.as_str()))
                    .unwrap_or_default();
                (key.into_owned(), v.span().start, v)
            })
            .collect()
    } else {
        vec![]
    }
}

fn notes_from(
    node: NodeRef<'_>,
    parent: &str,
    selected: bool,
    line: &impl Fn(usize) -> usize,
    parts: &mut Vec<Part>,
) {
    for (key, _, value) in children(node) {
        let note = selected || matches!(key.as_str(), "note" | "notes");
        if let Some(s) = value.as_scalar() {
            let body = s.value();
            if note && !body.trim().is_empty() && !note_fact(&body) {
                parts.push(Part {
                    key: parent.to_owned(),
                    line: line(value.span().start),
                    body: body.into_owned(),
                });
            }
        } else {
            notes_from(value, if note { parent } else { &key }, note, line, parts);
        }
    }
}

fn yaml_items(text: &str, notes: bool) -> Result<Vec<Part>, String> {
    let mut parts = Vec::new();
    let doc = Document::parse(text).map_err(|_| "invalid structured input")?;
    let breaks: Vec<_> = text.match_indices('\n').map(|(i, _)| i).collect();
    let line = |pos| 1 + breaks.partition_point(|i| *i < pos);
    if notes {
        for comment in doc
            .explain_comments()
            .map_err(|_| "invalid YAML comments")?
        {
            let body = comment.text().trim_start_matches('#').trim();
            if !body.is_empty() && !note_fact(body) && !comment.text().starts_with("#!") {
                parts.push(Part {
                    key: "comment".into(),
                    line: line(comment.span().start),
                    body: body.into(),
                });
            }
        }
    }
    let Some(root) = doc.root() else {
        return Ok(parts);
    };
    let data: Value = oneyaml::from_str(text).map_err(|_| "invalid structured input")?;
    prescan_value(&data)?;
    if notes {
        notes_from(root, "", false, &line, &mut parts);
    } else {
        if root.as_mapping().is_none() && root.as_sequence().is_none() {
            return Err("expected mapping or sequence".into());
        }
        for (key, start, node) in children(root) {
            let body = text
                .get(start..node.span().end)
                .ok_or("invalid item span")?
                .trim_end()
                .to_owned();
            parts.push(Part {
                key,
                line: line(start),
                body,
            });
        }
    }
    Ok(parts)
}
fn markdown_parts(text: &str, kind: ExtractKind) -> Result<Vec<Part>, String> {
    let frontmatter = kind == ExtractKind::Frontmatter;
    let sections = kind == ExtractKind::MarkdownSections;
    let mut headings = 0;
    let mut outline = Vec::new();
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let starts: Vec<_> = text.match_indices('\n').map(|(i, _)| i).collect();
    let part = |start: usize, end: usize, key: &str| Part {
        line: 1 + starts.partition_point(|i| *i < start),

        key: key.into(),
        body: text[start..end].trim_end().into(),
    };
    let mut parts = Vec::new();
    let mut heading = "";
    let mut depth = 0;
    let mut start = 0;
    for (event, span) in
        Parser::new_ext(text, Options::ENABLE_YAML_STYLE_METADATA_BLOCKS).into_offset_iter()
    {
        match event {
            Event::Start(Tag::MetadataBlock(_)) if frontmatter => {
                return Ok(vec![part(span.start, span.end, "")]);
            }
            Event::Start(Tag::Heading { level, .. }) if depth == 0 && !frontmatter => {
                if kind == ExtractKind::MarkdownOverview {
                    headings += 1;
                    if headings == 3 {
                        return Ok(vec![part(0, span.start, "")]);
                    }
                    continue;
                }
                if sections && span.start > start {
                    parts.push(part(start, span.start, ""));
                }
                if sections {
                    outline.push((parts.len(), level, text[span.clone()].trim_end()));
                }
                start = span.start;
                heading = text[span].trim_end();
            }
            Event::Start(Tag::Item) => {
                if depth == 0 && kind == ExtractKind::MarkdownItems {
                    parts.push(part(span.start, span.end, heading));
                }
                depth += 1;
            }
            Event::End(TagEnd::Item) => depth -= 1,
            _ => {}
        }
    }
    if frontmatter && text.lines().next().is_some_and(|line| line.trim() == "---") {
        return Err("unclosed frontmatter".into());
    }
    if sections || kind == ExtractKind::MarkdownOverview {
        parts.push(part(start, text.len(), ""));
    }
    // Track the last child of each open ancestor. A new sibling also
    // completes the forward context of the previous sibling.
    let mut stack: Vec<(usize, pulldown_cmark::HeadingLevel, &str)> = vec![];
    for (index, level, title) in outline {
        let mut sibling = None;
        while stack.last().is_some_and(|(_, l, _)| *l >= level) {
            let (previous, l, name) = stack.pop().unwrap();
            if l == level {
                sibling = Some(name);
                parts[previous].key.push_str(&format!("\nNext: {title}"));
            }
        }
        let chain = stack
            .iter()
            .map(|(_, _, s)| *s)
            .chain([title])
            .collect::<Vec<_>>()
            .join(" > ");
        parts[index].key = format!("Section: {chain}");
        if let Some(name) = sibling {
            parts[index].key.push_str(&format!("\nPrevious: {name}"))
        }
        stack.push((index, level, title));
    }
    Ok(parts)
}
// Borrow raw JSON subtrees so equal strings and escaped newlines keep
// their own physical source lines. serde_json validates depth before descent.
fn json_parts(text: &str, fields: &[String]) -> Result<Vec<Part>, String> {
    use serde_json::value::RawValue;
    fn visit(
        raw: &RawValue,
        path: &mut Vec<String>,
        fields: &[String],
        selected: Option<&str>,
        lines: &[usize],
        base: usize,
        out: &mut Vec<Part>,
    ) -> Result<(), String> {
        let selected = selected.or_else(|| {
            fields
                .iter()
                .find(|f| f.split('.').eq(path.iter().map(String::as_str)))
                .map(String::as_str)
        });
        let value = raw.get();
        match value.as_bytes()[0] {
            b'{' => {
                let map: std::collections::BTreeMap<String, &RawValue> =
                    serde_json::from_str(value).map_err(|_| "invalid JSON object")?;
                for (key, child) in map {
                    path.push(key);
                    visit(child, path, fields, selected, lines, base, out)?;
                    path.pop();
                }
            }
            b'[' => {
                let values: Vec<&RawValue> =
                    serde_json::from_str(value).map_err(|_| "invalid JSON array")?;
                for child in values {
                    visit(child, path, fields, selected, lines, base, out)?;
                }
            }
            b'"' if selected.is_some() => {
                let offset = value.as_ptr() as usize - base;
                out.push(Part {
                    line: 1 + lines.partition_point(|i| *i < offset),
                    key: selected.unwrap().to_owned(),
                    body: serde_json::from_str(value).map_err(|_| "invalid JSON string")?,
                });
            }
            _ => {}
        }
        Ok(())
    }
    if fields.is_empty() {
        return Err("missing JSON field selection".into());
    }
    let value: Value = serde_json::from_str(text).map_err(|_| "invalid JSON")?;
    prescan_value(&value)?;
    let raw: &RawValue = serde_json::from_str(text).map_err(|_| "invalid JSON")?;
    let lines: Vec<_> = text.match_indices('\n').map(|(i, _)| i).collect();
    let mut parts = vec![];
    visit(
        raw,
        &mut vec![],
        fields,
        None,
        &lines,
        text.as_ptr() as usize,
        &mut parts,
    )?;
    parts.sort_by_key(|p| p.line);
    Ok(parts)
}

fn privacy_line(text: &str, reason: &str, json: bool) -> Option<usize> {
    if let Some(n) = text
        .lines()
        .position(|line| scan_real_secret(line) == Some(reason))
    {
        return Some(n + 1);
    }
    if json {
        let mut rest = text;
        while let Some(start) = rest.find('"') {
            let mut stream =
                serde_json::Deserializer::from_str(&rest[start..]).into_iter::<String>();
            let value = stream.next()?.ok()?;
            if scan_real_secret(&value) == Some(reason) {
                return Some(
                    1 + text[..text.len() - rest.len() + start]
                        .matches('\n')
                        .count(),
                );
            }
            rest = &rest[start + stream.byte_offset()..];
        }
    }
    None
}

fn parts_for(kind: ExtractKind, text: &str) -> Result<Vec<Part>, String> {
    match kind {
        ExtractKind::JsonFields => Err("missing JSON field selection".into()),
        ExtractKind::WholeFile => Ok(vec![Part {
            line: 1,
            key: String::new(),
            body: text.to_string(),
        }]),
        ExtractKind::StructuredItems => yaml_items(text, false),
        ExtractKind::NoteFactResidual => yaml_items(text, true),
        ExtractKind::MarkdownItems
        | ExtractKind::MarkdownSections
        | ExtractKind::MarkdownOverview
        | ExtractKind::Frontmatter => markdown_parts(text, kind),
    }
}

/// Extract pieces for one file with secondary slicing and original line numbers.
pub fn extract_pieces(
    kind: ExtractKind,
    budget: usize,
    path: &str,
    text: &str,
) -> Result<Vec<Piece>, String> {
    extract_with_context(kind, budget, path, text, &[], "")
}
pub(crate) fn extract_with_context(
    kind: ExtractKind,
    budget: usize,
    path: &str,
    text: &str,
    fields: &[String],
    context: &str,
) -> Result<Vec<Piece>, String> {
    if text.contains('\0') {
        return Err("binary input".to_string());
    }
    if budget == 0 {
        return Err("item context too large".to_string());
    }
    prescan_text(text)?;
    if matches!(
        kind,
        ExtractKind::StructuredItems | ExtractKind::NoteFactResidual
    ) && path.ends_with(".json")
    {
        let value: Value = serde_json::from_str(text).map_err(|_| "invalid JSON")?;
        prescan_value(&value)?;
    }
    let mut pieces = Vec::new();
    let parts = if kind == ExtractKind::JsonFields {
        json_parts(text, fields)?
    } else {
        parts_for(kind, text)?
    };
    for part in parts {
        let prefix = if !part.key.is_empty()
            && matches!(
                kind,
                ExtractKind::MarkdownItems
                    | ExtractKind::MarkdownSections
                    | ExtractKind::JsonFields
                    | ExtractKind::NoteFactResidual
                    | ExtractKind::StructuredItems
            ) {
            format!("{}\n", part.key)
        } else {
            String::new()
        };
        let prefix = format!("{context}{prefix}");
        if char_len(&prefix) >= budget {
            return Err("item context too large".to_string());
        }
        prescan_text(&part.body)?;
        let chunks = if matches!(
            kind,
            ExtractKind::MarkdownSections | ExtractKind::MarkdownOverview
        ) && !part.body.trim().is_empty()
            && char_len(&part.body) + char_len(&prefix) <= budget
        {
            vec![TextChunk {
                start_line: part.line,
                end_line: part.line + part.body.lines().count() - 1,
                content: part.body,
            }]
        } else if kind == ExtractKind::MarkdownOverview
            && char_len(&part.body) + char_len(&prefix) > budget
        {
            return Err("markdown overview exceeds context budget".into());
        } else {
            chunk_text_with_lines(&part.body, budget - char_len(&prefix), part.line - 1)
        };
        for chunk in chunks {
            let state = format!("{prefix}{}", chunk.content);
            prescan_text(&state)?;
            pieces.push(Piece {
                path: path.to_string(),
                line: if kind == ExtractKind::JsonFields {
                    part.line
                } else {
                    chunk.start_line
                },
                end_line: if kind == ExtractKind::JsonFields {
                    part.line
                } else {
                    chunk.end_line
                },
                sha256: sha256_text(&state),
                item_key: part.key.clone(),
                prefilter_start: if matches!(
                    kind,
                    ExtractKind::MarkdownSections | ExtractKind::JsonFields
                ) {
                    prefix.len()
                } else {
                    context.len()
                },
                state,
            });
        }
    }
    Ok(pieces)
}

/// Adapter implementing the `Extractor` interface for one extraction mode.
#[derive(Debug, Clone, Copy)]
pub struct GenericExtractor {
    pub kind: ExtractKind,
    pub budget: usize,
}

impl Extractor for GenericExtractor {
    fn extract(&self, _rule: &Rule, path: &str, text: &str) -> Result<Vec<Slice>, String> {
        Ok(extract_pieces(self.kind, self.budget, path, text)?
            .into_iter()
            .map(Slice::from)
            .collect())
    }
}

pub(crate) fn is_reparse_or_symlink(path: &Path) -> bool {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn walk_selected(
    root: &Path,
    directory: &Path,
    patterns: &[&[globset::GlobMatcher]],
    stats: &mut ExtractStats,
    found: &mut Vec<(String, PathBuf)>,
) {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => {
            let mut items: Vec<_> = entries
                .inspect(|e| {
                    if e.is_err() {
                        stats.parse_errors += 1
                    }
                })
                .flatten()
                .collect();
            items.sort_by_key(|entry| entry.file_name());
            items
        }
        Err(_) => {
            stats.parse_errors += 1;
            return;
        }
    };
    for entry in entries {
        let Ok(name) = entry.file_name().into_string() else {
            stats.parse_errors += 1;
            continue;
        };
        if name.eq_ignore_ascii_case(".local-state")
            || name.eq_ignore_ascii_case(".agent-state")
            || (name.eq_ignore_ascii_case("state")
                && directory
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case(".local")))
        {
            continue;
        }
        let mut tails = Vec::new();
        for pattern in patterns {
            let mut pat = *pattern;
            if pat.first().is_some_and(|part| part.glob().glob() == "**") {
                tails.push(*pattern);
                if pat.len() == 1 {
                    tails.push(&pat[1..]);
                    continue;
                }
                pat = &pat[1..];
            }
            if !pat.is_empty() && pat[0].is_match(&name) {
                tails.push(&pat[1..]);
            }
        }
        if tails.is_empty() {
            continue;
        }
        let path = directory.join(&name);
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let low_name = name.to_ascii_lowercase();
        // Prune protected directories before opening them.
        if low_name == ".git"
            || is_onedrive_directory_name(&low_name)
            || denylist_reason(&deny_display(&path)) == Some("protected_access")
        {
            if patterns.iter().any(|pattern| {
                pattern
                    .first()
                    .is_some_and(|part| part.glob().glob() == name)
            }) {
                stats.blocked += 1;
                stats.blocked_paths.push(BlockedPath {
                    line: None,
                    path: rel,
                    reason: "protected_directory".to_string(),
                });
            }
            continue;
        }
        if !tails.iter().any(|t| t.is_empty()) && entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if let Some(reason) = denylist_reason(&rel) {
            stats.blocked += 1;
            stats.blocked_paths.push(BlockedPath {
                line: None,
                path: rel,
                reason: reason.to_string(),
            });
            continue;
        }
        if is_reparse_or_symlink(&path) {
            stats.blocked += 1;
            stats.blocked_paths.push(BlockedPath {
                line: None,
                path: rel,
                reason: "path_escape".to_string(),
            });
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                stats.parse_errors += 1;
                continue;
            }
        };
        if metadata.is_dir() {
            let next_patterns: Vec<_> = tails.into_iter().filter(|tail| !tail.is_empty()).collect();
            if !next_patterns.is_empty() {
                walk_selected(root, &path, &next_patterns, stats, found);
            }
        } else if tails.iter().any(|tail| tail.is_empty()) {
            if metadata.is_file() {
                found.push((rel, path));
            } else {
                stats.parse_errors += 1;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedFile {
    pub rel: String,
    pub path: PathBuf,
}

/// Only these complete selectors may switch from the checkout to account state.
pub fn delivery_pattern(patterns: &[String]) -> Option<&str> {
    let [path] = patterns else { return None };
    match path.strip_prefix("@delivery/")? {
        file @ ("commit*.md" | "intro*.md") => Some(file),
        _ => None,
    }
}

pub fn delivery_dir(home: &Path, root: &Path) -> Result<PathBuf, String> {
    let root = safe_root(root)?;
    let key = root.to_str().ok_or("non-UTF-8 project root")?;
    #[cfg(windows)]
    let key = key.strip_prefix(r"\\?\").unwrap_or(key).replace('\\', "/");
    #[cfg(windows)]
    let key = key.as_str();
    let dir = home.join(".local/state/truing").join(sha256_text(key));
    for part in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if is_reparse_or_symlink(part) {
            return Err("path_escape".into());
        }
    }
    Ok(dir)
}

/// Match repository files for the rule selectors, applying pruning and privacy.
pub fn selected_files(
    root: &Path,
    patterns: &[String],
) -> Result<(Vec<SelectedFile>, ExtractStats), String> {
    let root = safe_root(root)?;
    let compiled = patterns
        .iter()
        .map(|p| {
            p.split('/')
                .map(|part| {
                    globset::Glob::new(part)
                        .map(|g| g.compile_matcher())
                        .map_err(|e| e.to_string())
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let parsed_patterns: Vec<_> = compiled.iter().map(Vec::as_slice).collect();
    let mut stats = ExtractStats::default();
    let mut found = Vec::new();
    walk_selected(&root, &root, &parsed_patterns, &mut stats, &mut found);
    Ok((
        found
            .into_iter()
            .map(|(rel, path)| SelectedFile { rel, path })
            .collect(),
        stats,
    ))
}

/// Collect slices for a rule selector across a repository.
pub fn collect_repo(
    root: &Path,
    patterns: &[String],
    kind: ExtractKind,
    budget: usize,
    state_path: Option<&Path>,
) -> Result<(Vec<Piece>, ExtractStats), String> {
    let selector = crate::rules::Selector {
        paths: patterns.to_vec(),
        extract: kind,
        fields: vec![],
    };
    collect_in(
        &crate::scope::Scope::full(root)?,
        &selector,
        budget,
        state_path,
        None,
        "",
    )
}
pub(crate) fn collect_in(
    scope: &crate::scope::Scope,
    selector: &crate::rules::Selector,
    budget: usize,
    state_path: Option<&Path>,
    config: Option<&crate::rules::Config>,
    id: &str,
) -> Result<(Vec<Piece>, ExtractStats), String> {
    let root = &scope.root;
    let kind = selector.extract;
    let patterns = &selector.paths;
    let skip_state = state_path.map(|path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        }
    });
    let (files, mut stats) = if let Some(index) = &scope.index {
        let globs = patterns
            .iter()
            .map(|p| {
                globset::GlobBuilder::new(p)
                    .literal_separator(true)
                    .build()
                    .map(|g| g.compile_matcher())
                    .map_err(|_| "invalid selector")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut files = vec![];
        for rel in index.keys() {
            let low = rel.to_ascii_lowercase();
            if low
                .split('/')
                .any(|p| matches!(p, ".local-state" | ".agent-state"))
                || format!("/{low}/").contains("/.local/state/")
            {
                continue;
            }
            if matches!(
                denylist_reason(rel),
                Some("protected_access" | "denylisted_onedrive")
            ) && !patterns.iter().any(|p| denylist_reason(p).is_some())
            {
                continue;
            }
            if globs.iter().any(|g| g.is_match(rel)) {
                files.push(SelectedFile {
                    rel: rel.clone(),
                    path: root.join(rel),
                })
            }
        }
        (files, ExtractStats::default())
    } else {
        selected_files(root, patterns)?
    };
    stats.blocked_paths.retain(|b| scope.intersects(&b.path));
    stats.blocked = stats.blocked_paths.len();
    let mut pieces = Vec::new();
    for file in files {
        if !scope.includes(&file.rel) {
            continue;
        }
        let resolved = match scope.resolve(&file.path) {
            Ok(path) => path,
            Err(reason) => {
                stats.blocked += 1;
                stats.blocked_paths.push(BlockedPath {
                    line: None,
                    path: file.rel.clone(),
                    reason: if denylist_reason(&file.rel).is_some() {
                        reason
                    } else {
                        "path_escape".into()
                    },
                });
                continue;
            }
        };
        if skip_state.as_ref().is_some_and(|path| path == &resolved) {
            continue;
        }
        stats.files_seen += 1;
        let text = match scope.read(&resolved) {
            Ok(text) => text,
            Err(_) => {
                stats.parse_errors += 1;
                continue;
            }
        };
        let locked = config
            .and_then(|c| c.source_locks.get(&file.rel))
            .is_some_and(|lock| *lock == sha256_text(&text));
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let context = config
            .map(|c| c.context(id, &file.rel))
            .transpose()?
            .unwrap_or_default();
        let result = if locked {
            // A byte match exempts semantic inference only. Keep the same
            // privacy boundary even when the input is a locked snapshot.
            prescan_text(text).and_then(|_| {
                if kind == ExtractKind::JsonFields
                    || (file.rel.ends_with(".json")
                        && matches!(
                            kind,
                            ExtractKind::StructuredItems | ExtractKind::NoteFactResidual
                        ))
                {
                    let data: Value = serde_json::from_str(text).map_err(|_| "invalid JSON")?;
                    prescan_value(&data)?;
                } else if matches!(
                    kind,
                    ExtractKind::StructuredItems | ExtractKind::NoteFactResidual
                ) {
                    let data: Value =
                        oneyaml::from_str(text).map_err(|_| "invalid structured input")?;
                    prescan_value(&data)?;
                }
                stats.excluded += 1;
                Ok(vec![])
            })
        } else {
            extract_with_context(kind, budget, &file.rel, text, &selector.fields, &context)
        };
        match result {
            Ok(mut extracted) => pieces.append(&mut extracted),
            Err(reason) if reason.starts_with("secret_prescan_") => {
                stats.blocked += 1;
                stats.blocked_paths.push(BlockedPath {
                    line: privacy_line(
                        text,
                        &reason,
                        kind == ExtractKind::JsonFields || file.rel.ends_with(".json"),
                    ),
                    path: file.rel,
                    reason,
                });
            }
            Err(_) => {
                stats.parse_errors += 1;
            }
        }
    }
    Ok((pieces, stats))
}
