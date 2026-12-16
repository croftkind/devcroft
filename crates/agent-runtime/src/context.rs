use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canonical_or_normalized;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKindContext {
    SessionMain,
    SessionChild,
    SessionReview,
    PrReview,
    General,
}

impl ConversationKindContext {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionMain => "session_main",
            Self::SessionChild => "session_child",
            Self::SessionReview => "session_review",
            Self::PrReview => "pr_review",
            Self::General => "general",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingOverride {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}

/// Parsed view of `workspace_meta.routing_rules_json` used both for host routing resolution
/// and for summarizing workspace provider/model routing defaults to agents (e.g., `delegate_child`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingDefaults {
    #[serde(default)]
    pub default_provider: Option<String>,
    #[serde(default)]
    pub default_provider_instance_id: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    #[serde(default)]
    pub by_kind: BTreeMap<String, RoutingOverride>,
    #[serde(default)]
    pub by_repo: BTreeMap<String, RoutingOverride>,
    #[serde(default)]
    pub raw_json: String,
}

impl RoutingDefaults {
    pub fn parse(routing_rules_json: &str) -> Result<Self> {
        let trimmed = routing_rules_json.trim();
        if trimmed.is_empty() || trimmed == "{}" {
            return Ok(Self {
                raw_json: "{}".to_owned(),
                ..Self::default()
            });
        }
        let value: Value =
            serde_json::from_str(trimmed).context("parse workspace routing_rules_json")?;
        let mut parsed: Self =
            serde_json::from_value(value.clone()).context("decode workspace routing defaults")?;
        parsed.raw_json = serde_json::to_string_pretty(&value)?;
        Ok(parsed)
    }

    pub fn is_empty(&self) -> bool {
        self.default_provider.is_none()
            && self.default_provider_instance_id.is_none()
            && self.default_model.is_none()
            && self.default_effort.is_none()
            && self.by_kind.is_empty()
            && self.by_repo.is_empty()
            && (self.raw_json.trim().is_empty() || self.raw_json.trim() == "{}")
    }

    pub fn resolve_for(
        &self,
        kind: Option<ConversationKindContext>,
        repo_name: Option<&str>,
    ) -> RoutingOverride {
        let mut resolved = RoutingOverride {
            provider: self.default_provider.clone(),
            provider_instance_id: self.default_provider_instance_id.clone(),
            model: self.default_model.clone(),
            effort: self.default_effort.clone(),
        };
        if let Some(kind) = kind
            && let Some(ov) = self.by_kind.get(kind.as_str())
        {
            apply_override(&mut resolved, ov);
        }
        if let Some(repo) = repo_name
            && let Some(ov) = self.by_repo.get(repo)
        {
            apply_override(&mut resolved, ov);
        }
        resolved
    }
}

fn apply_override(target: &mut RoutingOverride, source: &RoutingOverride) {
    if source.provider.is_some() {
        target.provider = source.provider.clone();
    }
    if source.provider_instance_id.is_some() {
        target.provider_instance_id = source.provider_instance_id.clone();
    }
    if source.model.is_some() {
        target.model = source.model.clone();
    }
    if source.effort.is_some() {
        target.effort = source.effort.clone();
    }
}

pub const DEFAULT_ROUTING_RULES_MD: &str = "\
When delegating child threads (`delegate_child`) or starting code reviews (`start_review`), pass `role` to select the right preset:
- For normal day-to-day implementation, use `role: \"worker\"`.
- For complex or security-sensitive implementation, use `role: \"expert-worker\"`.
- For normal day-to-day review, use `role: \"reviewer\"`.
- For complex, security-sensitive, or architectural review, use `role: \"expert-reviewer\"`.
- If no role binding exists for the target provider, omit `model` and `effort` so Devcroft inherits this main thread's model and effort (on the same provider) or uses the target provider's default (cross-provider).
- Stay on the current provider by default (omit `provider` and `provider_instance_id`). Only delegate or review cross-provider when the user explicitly asks for another provider.
- If the user explicitly asks for a particular role, provider, model, or effort for certain work, follow their request.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRoleSpec {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRoleBindingSpec {
    pub role: String,
    pub model: String,
    pub effort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRoutingSummary {
    pub provider_instance_id: String,
    pub provider: String,
    pub display_name: String,
    pub default_model: String,
    pub default_effort: String,
    pub role_bindings: Vec<AgentRoleBindingSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredSkill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub scope: String,
}

#[derive(Debug, Clone, Default)]
pub struct LaunchContextInput {
    pub conversation_kind: Option<ConversationKindContext>,
    pub profile_instructions_md: String,
    pub profile_skills_dir: Option<PathBuf>,
    pub workspace_dir: Option<PathBuf>,
    pub workspace_routing_rules_json: String,
    pub repo_index_md: String,
    pub workspace_repos_root: Option<PathBuf>,
    pub session_repos_root: Option<PathBuf>,
    pub checked_out_repos: Vec<String>,
    pub locked_repos: Vec<String>,
    pub read_only_sibling_repos: Vec<String>,
    /// Rendered context for Tasks linked to this Session (descriptions, subtasks, artifacts, PRs, comments).
    pub linked_tasks_md: Option<String>,
    /// Bounded role-attributed conversation history used when starting a fresh native session
    /// (for example, when `cwd` changes or `thread/resume` is unavailable).
    pub conversation_handoff: Option<String>,
    /// Turn- or kind-specific extra guidance (e.g., review manifest).
    pub extra_instructions_md: Option<String>,
    /// Active turn provider/model/effort (surfaced to `session_main` for delegation/routing).
    pub current_provider_instance_id: Option<String>,
    pub current_model: Option<String>,
    pub current_effort: Option<String>,
    /// Profile-level agent role catalog (`worker`, `expert-worker`, `reviewer`, `expert-reviewer`,
    /// plus custom roles).
    pub profile_agent_roles: Vec<AgentRoleSpec>,
    /// Profile-level routing guidance markdown (falls back to `DEFAULT_ROUTING_RULES_MD` when empty).
    pub profile_routing_rules_md: String,
    /// Configured provider instances in the active Profile (surfaced to `session_main`).
    pub profile_providers: Vec<ProviderRoutingSummary>,
}

/// Provider-neutral launch context materialized strictly in memory (zero writes to any Git checkout).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaterializedLaunchContext {
    /// Combined developer instructions for the active turn (excludes `conversation_handoff`,
    /// which is appended only when starting a fresh native session rather than resuming).
    pub developer_instructions: String,
    /// Optional bounded history handoff to append only on fresh native session creation.
    pub conversation_handoff: Option<String>,
    pub routing_defaults: RoutingDefaults,
    pub skills: Vec<DiscoveredSkill>,
    pub skill_roots: Vec<PathBuf>,
    pub env_vars: BTreeMap<String, String>,
    pub conversation_kind: Option<ConversationKindContext>,
}

impl MaterializedLaunchContext {
    /// Returns the final developer instructions string for either a resumed session or a fresh
    /// session (which appends bounded `conversation_handoff` when present).
    pub fn instructions_for_session(&self, is_fresh_session: bool) -> Option<String> {
        let mut parts = Vec::new();
        if !self.developer_instructions.trim().is_empty() {
            parts.push(self.developer_instructions.trim().to_owned());
        }
        if is_fresh_session
            && let Some(handoff) = self
                .conversation_handoff
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            parts.push(format!("## Prior Conversation Context\n\n{handoff}"));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n\n"))
        }
    }
}

pub struct LaunchContextMaterializer;

impl LaunchContextMaterializer {
    /// Composes Profile + Workspace `AGENTS.md`, routing defaults, Repository Index, skills, and
    /// task repo-lock scope into a `MaterializedLaunchContext` without touching any Git checkout.
    pub fn materialize(input: &LaunchContextInput) -> Result<MaterializedLaunchContext> {
        Self::build(input, None)
    }

    /// Keep per-turn checkout permissions out of a resident system prompt.
    pub fn materialize_session(
        input: &LaunchContextInput,
    ) -> Result<(MaterializedLaunchContext, String)> {
        let mut scope = String::new();
        let launch = Self::build(input, Some(&mut scope))?;
        Ok((launch, scope))
    }

    fn build(
        input: &LaunchContextInput,
        mut turn_scope: Option<&mut String>,
    ) -> Result<MaterializedLaunchContext> {
        let routing_defaults = RoutingDefaults::parse(&input.workspace_routing_rules_json)?;

        let workspace_agents_md = match &input.workspace_dir {
            Some(ws_dir) => read_optional_text(&ws_dir.join("AGENTS.md"))?,
            None => None,
        };

        let mut skill_roots = Vec::new();
        let mut skills_by_name: BTreeMap<String, DiscoveredSkill> = BTreeMap::new();

        if let Some(profile_skills_dir) = input
            .profile_skills_dir
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        {
            let canonical = canonical_or_normalized(profile_skills_dir);
            skill_roots.push(canonical.clone());
            for skill in discover_skills_in_dir(&canonical, "profile")? {
                skills_by_name.insert(skill.name.clone(), skill);
            }
        }

        if let Some(ws_dir) = input.workspace_dir.as_ref() {
            let ws_skills_dir = ws_dir.join("skills");
            if ws_skills_dir.is_dir() {
                let canonical = canonical_or_normalized(&ws_skills_dir);
                if !skill_roots.contains(&canonical) {
                    skill_roots.push(canonical.clone());
                }
                // Workspace skills override profile skills with the same name.
                for skill in discover_skills_in_dir(&canonical, "workspace")? {
                    skills_by_name.insert(skill.name.clone(), skill);
                }
            }
        }

        let skills: Vec<DiscoveredSkill> = skills_by_name.into_values().collect();
        let mut env_vars = BTreeMap::new();
        let mut sections = Vec::new();

        if let Some(ws_repos_root) = input
            .workspace_repos_root
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
        {
            let canonical_ws_repos = canonical_or_normalized(ws_repos_root);
            env_vars.insert(
                "DEVCROFT_WORKSPACE_REPOS".to_owned(),
                canonical_ws_repos.to_string_lossy().into_owned(),
            );
        }

        if let Some(session_root) = input
            .session_repos_root
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
        {
            let canonical_session_root = canonical_or_normalized(session_root);
            env_vars.insert(
                "DEVCROFT_SESSION_ROOT".to_owned(),
                canonical_session_root.to_string_lossy().into_owned(),
            );
            let scope_lines = if input.conversation_kind
                == Some(ConversationKindContext::SessionReview)
            {
                vec![
                    "## Devcroft Review Snapshot Scope".to_owned(),
                    format!(
                        "- Disposable review snapshot root (`DEVCROFT_SESSION_ROOT`): `{}`",
                        canonical_session_root.display()
                    ),
                    "- Conversation kind: `session_review`".to_owned(),
                    "- This is a disposable CoW snapshot of the session's checked-out repositories. Run builds, tests, and linters freely here; canonical session checkouts are never modified."
                        .to_owned(),
                ]
            } else {
                let mut lines = vec![
                    "## Devcroft Session Execution Scope".to_owned(),
                    format!(
                        "- Session checkout root (`DEVCROFT_SESSION_ROOT`, your current working directory): `{}`",
                        canonical_session_root.display()
                    ),
                ];
                if let Some(ws_repos) = env_vars.get("DEVCROFT_WORKSPACE_REPOS") {
                    lines.push(format!(
                        "- Workspace exploration mirrors (`DEVCROFT_WORKSPACE_REPOS`, READ-ONLY — never edit files here): `{ws_repos}`"
                    ));
                }
                if let Some(kind) = input.conversation_kind {
                    lines.push(format!("- Conversation kind: `{}`", kind.as_str()));
                }
                if input.checked_out_repos.is_empty() {
                    lines.push(
                        "- Checked-out repositories in this session: none yet. Explore repositories read-only under `$DEVCROFT_WORKSPACE_REPOS/<repo>`, and call the `checkout_repo` MCP tool before making any edits so an isolated checkout is materialized at `./<repo>`."
                            .to_owned(),
                    );
                } else {
                    lines.push(format!(
                        "- Checked-out repositories in this session (`./<repo>`): {}",
                        input
                            .checked_out_repos
                            .iter()
                            .map(|r| format!("`{r}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if !input.locked_repos.is_empty() {
                    lines.push(format!(
                        "- Write-locked repositories for this turn: {}",
                        input
                            .locked_repos
                            .iter()
                            .map(|r| format!("`{r}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if !input.read_only_sibling_repos.is_empty() {
                    lines.push(format!(
                        "- Sibling repositories currently locked by another thread (do not edit): {}",
                        input
                            .read_only_sibling_repos
                            .iter()
                            .map(|r| format!("`{r}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                lines
            };
            if let Some(refresh) = turn_scope.as_deref_mut() {
                *refresh = scope_lines.join("\n");
            } else {
                sections.push(scope_lines.join("\n"));
            }
        } else if let Some(kind) = input.conversation_kind {
            if kind == ConversationKindContext::General {
                sections.push(
                    "## Devcroft Runtime Context\n- Conversation kind: `general`\n- Execution scope: Host access starting in your profile scratch directory."
                        .to_owned(),
                );
            } else if kind == ConversationKindContext::PrReview {
                sections.push(
                    "## Devcroft PR Review Context\n- Conversation kind: `pr_review` (read-only)\n- Use `read_pr_diff` and `read_pr_comments` to inspect the pull request diff and existing GitHub review threads.\n- Use `materialize_pr_checkout` only when you need full repository context beyond the diff; it populates your working directory at the PR head commit.\n- Use `draft_pr_comment` to create local review comment drafts pinned to the current `head_oid`. Drafts are NEVER auto-posted to GitHub; the user must review and explicitly confirm posting."
                        .to_owned(),
                );
            } else {
                sections.push(format!(
                    "## Devcroft Runtime Context\n- Conversation kind: `{}`",
                    kind.as_str()
                ));
            }
        }

        if let Some(linked_tasks) = input
            .linked_tasks_md
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(refresh) = turn_scope {
                if !refresh.is_empty() {
                    refresh.push_str("\n\n");
                }
                refresh.push_str(linked_tasks);
            } else {
                sections.push(linked_tasks.to_owned());
            }
        }

        let profile_md = input.profile_instructions_md.trim();
        if !profile_md.is_empty() {
            sections.push(format!("## Profile Instructions\n\n{profile_md}"));
        }

        if let Some(ws_md) = workspace_agents_md
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            sections.push(format!("## Workspace Instructions (AGENTS.md)\n\n{ws_md}"));
        }

        if !routing_defaults.is_empty() {
            sections.push(format!(
                "## Workspace Provider Routing Defaults\n\n```json\n{}\n```",
                routing_defaults.raw_json
            ));
        }

        if input.conversation_kind == Some(ConversationKindContext::SessionMain) {
            if let Some(catalog) = format_available_providers_and_roles(input) {
                sections.push(catalog);
            }
            let routing_policy = input.profile_routing_rules_md.trim();
            let effective_policy = if routing_policy.is_empty() {
                DEFAULT_ROUTING_RULES_MD
            } else {
                routing_policy
            };
            sections.push(format!(
                "## Delegation & Routing Rules\n\n{effective_policy}"
            ));
        }

        let repo_index = input.repo_index_md.trim();
        if !repo_index.is_empty() {
            sections.push(format!("## Workspace Repository Index\n\n{repo_index}"));
        }

        if !skills.is_empty() {
            let mut lines = vec![
                "## Available Skills".to_owned(),
                "Read a skill's `SKILL.md` file when relevant to the current task:".to_owned(),
            ];
            for skill in &skills {
                if skill.description.is_empty() {
                    lines.push(format!(
                        "- `{}` ({}): `{}`",
                        skill.name,
                        skill.scope,
                        skill.path.display()
                    ));
                } else {
                    lines.push(format!(
                        "- `{}` ({}): {} (`{}`)",
                        skill.name,
                        skill.scope,
                        skill.description,
                        skill.path.display()
                    ));
                }
            }
            sections.push(lines.join("\n"));
        }

        if input.conversation_kind.is_some() {
            sections.push(
                "## Devcroft Wiki\n\nUse the `devcroft` MCP tools `search_wiki` and `read_wiki_entry` for shared notes. Use `upsert_wiki_entry` and `delete_wiki_entry` to make versioned changes. Read an entry before editing it and preserve relevant Markdown and YAML frontmatter. Use `[[folder/slug]]` to link entries."
                    .to_owned(),
            );
        }

        if let Some(extra) = input
            .extra_instructions_md
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            sections.push(extra.to_owned());
        }

        let conversation_handoff = input
            .conversation_handoff
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        Ok(MaterializedLaunchContext {
            developer_instructions: sections.join("\n\n"),
            conversation_handoff,
            routing_defaults,
            skills,
            skill_roots,
            env_vars,
            conversation_kind: input.conversation_kind,
        })
    }
}

fn format_available_providers_and_roles(input: &LaunchContextInput) -> Option<String> {
    if input.profile_agent_roles.is_empty() && input.profile_providers.is_empty() {
        return None;
    }

    let mut lines = vec!["## Available Providers & Agent Roles".to_owned()];

    if let Some(current_pi) = input
        .current_provider_instance_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let current_label = input
            .profile_providers
            .iter()
            .find(|p| p.provider_instance_id == current_pi)
            .map(|p| {
                format!(
                    "{} (`{}`, id `{}`)",
                    p.display_name, p.provider, p.provider_instance_id
                )
            })
            .unwrap_or_else(|| format!("`{current_pi}`"));
        let model = input
            .current_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("provider default");
        let effort = input
            .current_effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        lines.push(format!(
            "- Current main thread: {current_label}, model `{model}`, effort `{effort}`"
        ));
    }

    if !input.profile_agent_roles.is_empty() {
        lines.push(String::new());
        lines.push("### Agent Roles".to_owned());
        for role in &input.profile_agent_roles {
            if role.description.trim().is_empty() {
                lines.push(format!("- `{}`", role.name));
            } else {
                lines.push(format!("- `{}`: {}", role.name, role.description.trim()));
            }
        }
    }

    if !input.profile_providers.is_empty() {
        lines.push(String::new());
        lines.push("### Configured Providers".to_owned());
        for provider in &input.profile_providers {
            let current_tag = if input.current_provider_instance_id.as_deref()
                == Some(provider.provider_instance_id.as_str())
            {
                " [current]"
            } else {
                ""
            };
            let default_summary = match (
                provider.default_model.trim().is_empty(),
                provider.default_effort.trim().is_empty(),
            ) {
                (false, false) => format!(
                    "default `{}` ({})",
                    provider.default_model.trim(),
                    provider.default_effort.trim()
                ),
                (false, true) => format!("default `{}`", provider.default_model.trim()),
                (true, false) => format!("default effort {}", provider.default_effort.trim()),
                (true, true) => "provider default".to_owned(),
            };
            let bindings_summary = if provider.role_bindings.is_empty() {
                "no role bindings (falls back to main thread or provider default)".to_owned()
            } else {
                provider
                    .role_bindings
                    .iter()
                    .map(|b| {
                        let m = if b.model.trim().is_empty() {
                            "inherit"
                        } else {
                            b.model.trim()
                        };
                        if b.effort.trim().is_empty() {
                            format!("{}=`{m}`", b.role)
                        } else {
                            format!("{}=`{m}` ({})", b.role, b.effort.trim())
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            lines.push(format!(
                "- {}{current_tag} (provider: `{}`, id: `{}`, {default_summary}): {bindings_summary}",
                provider.display_name, provider.provider, provider.provider_instance_id
            ));
        }
    }

    Some(lines.join("\n"))
}

fn read_optional_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("read {}", path.display())),
    }
}

fn discover_skills_in_dir(root: &Path, scope: &str) -> Result<Vec<DiscoveredSkill>> {
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in
        fs::read_dir(root).with_context(|| format!("read skills dir {}", root.display()))?
    {
        entries.push(entry?.path());
    }
    entries.sort();

    let mut skills = Vec::new();
    for path in entries {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            let skill_md = path.join("SKILL.md");
            if skill_md.is_file() {
                let raw = fs::read_to_string(&skill_md)
                    .with_context(|| format!("read {}", skill_md.display()))?;
                let (fm_name, fm_desc) = parse_frontmatter(&raw);
                let name = fm_name.unwrap_or_else(|| file_name.to_owned());
                skills.push(DiscoveredSkill {
                    name,
                    description: fm_desc.unwrap_or_default(),
                    path: canonical_or_normalized(&skill_md),
                    scope: scope.to_owned(),
                });
            }
        } else if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            let raw =
                fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
            let (fm_name, fm_desc) = parse_frontmatter(&raw);
            let name = fm_name.unwrap_or_else(|| stem.to_owned());
            skills.push(DiscoveredSkill {
                name,
                description: fm_desc.unwrap_or_default(),
                path: canonical_or_normalized(&path),
                scope: scope.to_owned(),
            });
        }
    }
    Ok(skills)
}

fn parse_frontmatter(raw: &str) -> (Option<String>, Option<String>) {
    let mut lines = raw.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut name = None;
    let mut description = None;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("name:") {
            let value = unquote_yaml_scalar(rest);
            if !value.is_empty() {
                name = Some(value);
            }
        } else if let Some(rest) = trimmed.strip_prefix("description:") {
            let value = unquote_yaml_scalar(rest);
            if !value.is_empty() {
                description = Some(value);
            }
        }
    }
    (name, description)
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}
