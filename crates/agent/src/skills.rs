//! 2-phase progressive `SKILL.md` playbook loader (`SkillCatalog` + `LoadSkillTool`) and
//! deterministic trigger matching for `CalmBridge`.
//!
//! Architecture & security guarantees:
//! - **Phase 1 (Catalog):** Only compact `(name, description, triggers)` entries parsed from
//!   YAML frontmatter enter the initial system prompt, avoiding context bloat across dozens of skills.
//! - **Phase 2 (On-Demand Load):** Full `SKILL.md` markdown instructions and optional companion
//!   files (`references/...`) load on demand via the read-only `load_skill` tool (or deterministic
//!   `CalmBridge` trigger), strictly guarded against path traversal (`..`, absolute paths, symlinks).
//! - **Non-escalation:** A skill's optional `allowed_tools` metadata NEVER registers new tools
//!   into [`crate::ToolRegistry`] and NEVER bypasses HITL `Grant<ToolApproved>` policies.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::provider::ToolSchema;
use crate::tool::{AgentTool, ToolContext, ToolError, ToolFuture, ToolOutput};

/// Default tool name registered by [`LoadSkillTool`].
pub const LOAD_SKILL_TOOL_NAME: &str = "load_skill";

/// Errors returned while loading or validating `SKILL.md` playbooks.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SkillError {
    /// Filesystem read failed.
    #[error("skill I/O error: {0}")]
    Io(#[from] io::Error),
    /// Invalid or missing YAML frontmatter (`name` / `description`).
    #[error("invalid SKILL.md frontmatter: {0}")]
    InvalidFrontmatter(String),
    /// Companion file request attempted path traversal or escaped the skill directory.
    #[error("unsafe skill file path `{0}`")]
    UnsafePath(String),
    /// Requested skill or companion file was not found.
    #[error("skill or file not found: {0}")]
    NotFound(String),
}

/// Compact Phase-1 skill metadata parsed from `SKILL.md` YAML frontmatter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMetadata {
    /// Unique lowercase skill identifier (e.g. `"incident-triage"`).
    pub name: String,
    /// Concise summary shown to the LLM in Phase-1 catalog prompt.
    pub description: String,
    /// Optional deterministic keyword/prefix triggers for `CalmBridge`.
    #[serde(default)]
    pub triggers: Vec<String>,
    /// Optional advisory tool subset declared by the skill (can only narrow, never expand or bypass HITL).
    #[serde(default)]
    pub allowed_tools: Vec<String>,
}

/// Complete skill definition containing Phase-1 metadata, Phase-2 markdown body, and optional
/// companion reference files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillDefinition {
    /// Frontmatter metadata.
    pub meta: SkillMetadata,
    /// Full markdown instructions body (loaded on demand in Phase 2).
    pub body: String,
    /// Optional root directory on disk for safe read-only companion file reads.
    pub root_dir: Option<PathBuf>,
    /// Optional in-memory companion files (`relative/path.md` -> content).
    pub inline_files: BTreeMap<String, String>,
}

impl SkillDefinition {
    /// Parse a `SKILL.md` document containing `---` YAML frontmatter + markdown body.
    ///
    /// # Errors
    /// Returns [`SkillError::InvalidFrontmatter`] if frontmatter or required fields are missing.
    pub fn parse_markdown(raw: &str, root_dir: Option<PathBuf>) -> Result<Self, SkillError> {
        let trimmed = raw.trim_start_matches('\u{feff}');
        let rest = trimmed
            .strip_prefix("---\n")
            .or_else(|| trimmed.strip_prefix("---\r\n"))
            .ok_or_else(|| {
                SkillError::InvalidFrontmatter(String::from("missing opening `---` frontmatter"))
            })?;
        let (frontmatter, body) = split_frontmatter(rest).ok_or_else(|| {
            SkillError::InvalidFrontmatter(String::from("missing closing `---` frontmatter"))
        })?;
        let meta = parse_simple_yaml_frontmatter(frontmatter)?;
        Ok(Self {
            meta,
            body: body.trim().to_owned(),
            root_dir,
            inline_files: BTreeMap::new(),
        })
    }

    /// Attach an in-memory read-only companion file (for example `"references/checklist.md"`).
    ///
    /// # Errors
    /// Returns [`SkillError::UnsafePath`] if `relative_path` attempts traversal.
    pub fn with_inline_file(
        mut self,
        relative_path: impl Into<String>,
        content: impl Into<String>,
    ) -> Result<Self, SkillError> {
        let rel = relative_path.into();
        validate_relative_skill_path(&rel)?;
        self.inline_files.insert(rel, content.into());
        Ok(self)
    }

    /// Read a companion file safely within this skill's directory or inline files.
    ///
    /// # Errors
    /// Returns [`SkillError::UnsafePath`] on traversal attempts or [`SkillError::NotFound`] if absent.
    pub fn read_companion_file(&self, relative_path: &str) -> Result<String, SkillError> {
        let clean = validate_relative_skill_path(relative_path)?;
        if let Some(inline) = self.inline_files.get(&clean) {
            return Ok(inline.clone());
        }
        let Some(root) = &self.root_dir else {
            return Err(SkillError::NotFound(clean));
        };
        let canonical_root = fs::canonicalize(root)?;
        let candidate = canonical_root.join(&clean);
        if !candidate.exists() {
            return Err(SkillError::NotFound(clean));
        }
        let canonical_target = fs::canonicalize(&candidate)?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err(SkillError::UnsafePath(relative_path.to_owned()));
        }
        Ok(fs::read_to_string(canonical_target)?)
    }
}

/// Catalog of registered `SKILL.md` playbooks supporting Phase-1 system prompt rendering,
/// Phase-2 on-demand [`LoadSkillTool`], and deterministic trigger matching.
#[derive(Clone, Debug, Default)]
pub struct SkillCatalog {
    skills: BTreeMap<String, SkillDefinition>,
}

impl SkillCatalog {
    /// Create an empty [`SkillCatalog`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a parsed [`SkillDefinition`].
    #[must_use]
    pub fn register(mut self, skill: SkillDefinition) -> Self {
        self.skills.insert(skill.meta.name.clone(), skill);
        self
    }

    /// Parse and register a `SKILL.md` string in memory.
    ///
    /// # Errors
    /// Returns [`SkillError::InvalidFrontmatter`] if frontmatter parsing fails.
    pub fn register_markdown(mut self, raw: &str) -> Result<Self, SkillError> {
        let def = SkillDefinition::parse_markdown(raw, None)?;
        self.skills.insert(def.meta.name.clone(), def);
        Ok(self)
    }

    /// Scan `dir` for `<skill-name>/SKILL.md` subdirectories and load all valid skills.
    ///
    /// # Errors
    /// Returns [`SkillError`] on I/O failure or malformed `SKILL.md`.
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self, SkillError> {
        let mut catalog = Self::new();
        let root = dir.as_ref();
        if !root.exists() {
            return Ok(catalog);
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(root)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        entries.sort();
        for path in entries {
            if !path.is_dir() {
                continue;
            }
            let skill_file = path.join("SKILL.md");
            if !skill_file.is_file() {
                continue;
            }
            let raw = fs::read_to_string(&skill_file)?;
            let def = SkillDefinition::parse_markdown(&raw, Some(path))?;
            catalog.skills.insert(def.meta.name.clone(), def);
        }
        Ok(catalog)
    }

    /// Look up a skill by exact name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&SkillDefinition> {
        self.skills.get(name)
    }

    /// Return all skills in deterministic name order.
    pub fn iter(&self) -> impl Iterator<Item = &SkillDefinition> {
        self.skills.values()
    }

    /// Number of loaded skills.
    #[must_use]
    pub fn len(&self) -> usize {
        self.skills.len()
    }

    /// Returns `true` when no skills are loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    /// Deterministically match a user utterance against declared skill `triggers`
    /// (case-insensitive substring/prefix match, used by `CalmBridge` or pre-turn activation).
    #[must_use]
    pub fn match_trigger(&self, user_text: &str) -> Option<&SkillDefinition> {
        let lower = user_text.to_ascii_lowercase();
        self.skills.values().find(|def| {
            def.meta
                .triggers
                .iter()
                .any(|trig| !trig.is_empty() && lower.contains(&trig.to_ascii_lowercase()))
        })
    }

    /// Render the Phase-1 compact catalog block appended to the agent's system prompt.
    #[must_use]
    pub fn render_catalog_prompt(&self) -> Option<String> {
        if self.skills.is_empty() {
            return None;
        }
        let mut out = String::from(
            "Available skills (call `load_skill` with `name` when a task matches a skill; never invent unlisted skills):\n",
        );
        for def in self.skills.values() {
            let _ = write!(out, "- `{}`: {}", def.meta.name, def.meta.description);
            if !def.meta.triggers.is_empty() {
                let _ = write!(out, " (triggers: {})", def.meta.triggers.join(", "));
            }
            out.push('\n');
        }
        Some(out)
    }

    /// Build the Phase-2 read-only [`LoadSkillTool`] exposing this catalog to [`crate::ToolRegistry`].
    #[must_use]
    pub fn into_tool(self: Arc<Self>) -> LoadSkillTool {
        LoadSkillTool::new(self)
    }
}

/// Phase-2 read-only [`AgentTool`] (`load_skill`) loading a skill's full `SKILL.md` instructions
/// or a validated companion file on demand.
#[derive(Clone, Debug)]
pub struct LoadSkillTool {
    catalog: Arc<SkillCatalog>,
}

impl LoadSkillTool {
    /// Wrap a shared [`SkillCatalog`] as an [`AgentTool`].
    #[must_use]
    pub const fn new(catalog: Arc<SkillCatalog>) -> Self {
        Self { catalog }
    }
}

impl AgentTool for LoadSkillTool {
    fn schema(&self) -> ToolSchema {
        let names: Vec<Value> = self
            .catalog
            .iter()
            .map(|s| Value::String(s.meta.name.clone()))
            .collect();
        ToolSchema::read_only(
            LOAD_SKILL_TOOL_NAME,
            "Load the full SKILL.md playbook instructions or a read-only companion reference file for an available skill.",
            json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "enum": names,
                        "description": "Exact skill name from the Available skills catalog"
                    },
                    "file": {
                        "type": "string",
                        "description": "Optional relative companion file path inside the skill directory (e.g. `references/runbook.md`)"
                    }
                },
                "required": ["name"]
            }),
        )
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ToolError::definite("missing non-empty string field `name`"))?;
            let skill = self
                .catalog
                .get(name)
                .ok_or_else(|| ToolError::definite(format!("unknown skill `{name}`")))?;

            if let Some(rel) = args
                .get("file")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let content = skill
                    .read_companion_file(rel)
                    .map_err(|err| ToolError::definite(err.to_string()))?;
                return Ok(ToolOutput::json(json!({
                    "skill": skill.meta.name,
                    "file": rel,
                    "content": content,
                })));
            }

            Ok(ToolOutput::json(json!({
                "skill": skill.meta.name,
                "description": skill.meta.description,
                "allowed_tools": skill.meta.allowed_tools,
                "instructions": skill.body,
            })))
        })
    }
}

fn split_frontmatter(rest: &str) -> Option<(&str, &str)> {
    let mut offset = 0_usize;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']).trim();
        if trimmed == "---" {
            let fm = &rest[..offset];
            let body = &rest[offset + line.len()..];
            return Some((fm, body));
        }
        offset += line.len();
    }
    None
}

fn parse_simple_yaml_frontmatter(fm: &str) -> Result<SkillMetadata, SkillError> {
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut triggers: Vec<String> = Vec::new();
    let mut allowed_tools: Vec<String> = Vec::new();
    let mut active_list: Option<&str> = None;

    for raw_line in fm.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(item) = line.strip_prefix("- ") {
            let cleaned = unquote_yaml(item.trim());
            if active_list == Some("triggers") {
                triggers.push(cleaned);
            } else if active_list == Some("allowed_tools") {
                allowed_tools.push(cleaned);
            }
            continue;
        }
        active_list = None;
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "name" => name = Some(unquote_yaml(val)),
            "description" => description = Some(unquote_yaml(val)),
            "triggers" => {
                if val.is_empty() {
                    active_list = Some("triggers");
                } else {
                    triggers.extend(parse_inline_yaml_list(val));
                }
            }
            "allowed_tools" | "allowed-tools" => {
                if val.is_empty() {
                    active_list = Some("allowed_tools");
                } else {
                    allowed_tools.extend(parse_inline_yaml_list(val));
                }
            }
            _ => {}
        }
    }

    let name = name
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SkillError::InvalidFrontmatter(String::from("missing `name` field")))?;
    let description = description.filter(|s| !s.is_empty()).ok_or_else(|| {
        SkillError::InvalidFrontmatter(String::from("missing `description` field"))
    })?;

    Ok(SkillMetadata {
        name,
        description,
        triggers,
        allowed_tools,
    })
}

fn unquote_yaml(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return trimmed[1..trimmed.len() - 1].to_owned();
    }
    trimmed.to_owned()
}

fn parse_inline_yaml_list(raw: &str) -> Vec<String> {
    let inner = raw
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw);
    inner
        .split(',')
        .map(unquote_yaml)
        .filter(|s| !s.is_empty())
        .collect()
}

fn validate_relative_skill_path(rel: &str) -> Result<String, SkillError> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.contains('\\') {
        return Err(SkillError::UnsafePath(rel.to_owned()));
    }
    let mut parts = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| SkillError::UnsafePath(rel.to_owned()))?;
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SkillError::UnsafePath(rel.to_owned()));
            }
        }
    }
    if parts.is_empty() {
        return Err(SkillError::UnsafePath(rel.to_owned()));
    }
    Ok(parts.join("/"))
}
