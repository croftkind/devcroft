use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderDriver {
    Codex,
    Claude,
    Antigravity,
    Scripted,
}

impl ProviderDriver {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
            Self::Scripted => "scripted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "antigravity" => Some(Self::Antigravity),
            "scripted" => Some(Self::Scripted),
            _ => None,
        }
    }

    /// Ambient provider credential environment variables scrubbed before launching a subprocess
    /// so user shell exports never bleed across isolated Profiles.
    pub fn credential_env_unset_list(self) -> &'static [&'static str] {
        const CODEX_UNSET: &[&str] = &[
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "OPENAI_ORGANIZATION",
            "OPENAI_PROJECT",
            "OPENAI_BASE_URL",
            "CODEX_HOME",
        ];
        const CLAUDE_UNSET: &[&str] = &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
            "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
            "ANTHROPIC_PROFILE",
            "ANTHROPIC_FEDERATION_RULE_ID",
            "ANTHROPIC_ORGANIZATION_ID",
            "ANTHROPIC_IDENTITY_TOKEN",
            "ANTHROPIC_IDENTITY_TOKEN_FILE",
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_CONFIG_DIR",
        ];
        const ANTIGRAVITY_UNSET: &[&str] = &[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "ANTIGRAVITY_API_KEY",
        ];
        match self {
            Self::Codex => CODEX_UNSET,
            Self::Claude => CLAUDE_UNSET,
            Self::Antigravity => ANTIGRAVITY_UNSET,
            Self::Scripted => &[],
        }
    }

    pub fn home_env_vars(self, profile_home: &Path) -> Vec<(String, String)> {
        let home_str = profile_home.to_string_lossy().into_owned();
        match self {
            Self::Codex => vec![("CODEX_HOME".to_owned(), home_str)],
            Self::Claude => vec![
                ("CLAUDE_CONFIG_DIR".to_owned(), home_str),
                (
                    "ANTHROPIC_CONFIG_DIR".to_owned(),
                    profile_home
                        .join("anthropic")
                        .to_string_lossy()
                        .into_owned(),
                ),
            ],
            Self::Antigravity => vec![("HOME".to_owned(), home_str)],
            Self::Scripted => Vec::new(),
        }
    }
}

pub fn github_env_vars(gh_config_dir: &Path) -> Vec<(String, String)> {
    vec![(
        "GH_CONFIG_DIR".to_owned(),
        gh_config_dir.to_string_lossy().into_owned(),
    )]
}

const GITHUB_CREDENTIAL_UNSET: &[&str] = &["GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileAccountConfig {
    pub provider: ProviderDriver,
    #[serde(default)]
    pub managed_home: Option<PathBuf>,
    #[serde(default)]
    pub home_dir: Option<PathBuf>,
    #[serde(default)]
    pub login_generation: Option<String>,
    #[serde(default)]
    pub gh_config_dir: Option<PathBuf>,
    #[serde(default)]
    pub git_author_name: Option<String>,
    #[serde(default)]
    pub git_author_email: Option<String>,
    #[serde(default)]
    pub ssh_command: Option<String>,
    /// Optional provider-specific JSON config object from `provider_instances.config_json`.
    #[serde(default)]
    pub config_json: Option<String>,
}

impl ProfileAccountConfig {
    pub fn for_driver(provider: ProviderDriver) -> Self {
        Self {
            provider,
            managed_home: None,
            home_dir: None,
            login_generation: None,
            gh_config_dir: None,
            git_author_name: None,
            git_author_email: None,
            ssh_command: None,
            config_json: None,
        }
    }

    pub fn uses_isolated_codex_home(&self) -> bool {
        self.provider == ProviderDriver::Codex
            && self
                .home_dir
                .as_ref()
                .is_some_and(|p| !p.as_os_str().is_empty())
    }

    pub fn parsed_config_object(&self) -> Option<serde_json::Map<String, Value>> {
        let raw = self.config_json.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|v| v.as_object().cloned())
    }
}

/// Deterministic set of environment removals and explicit assignments applied before spawning
/// a provider subprocess.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScrubbedEnv {
    pub unset: BTreeSet<String>,
    pub set: BTreeMap<String, String>,
}

impl ScrubbedEnv {
    pub fn build(
        account: &ProfileAccountConfig,
        temp_dir: Option<&Path>,
        extra_env: &BTreeMap<String, String>,
    ) -> Self {
        let mut unset = BTreeSet::new();
        let mut set = BTreeMap::new();

        // Always scrub ambient credentials for all providers so cross-provider keys
        // in the user's shell never leak into a sandboxed agent subprocess.
        for driver in [
            ProviderDriver::Codex,
            ProviderDriver::Claude,
            ProviderDriver::Antigravity,
        ] {
            for key in driver.credential_env_unset_list() {
                unset.insert((*key).to_owned());
            }
        }

        if let Some(gh_dir) = account
            .gh_config_dir
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
        {
            for key in GITHUB_CREDENTIAL_UNSET {
                unset.insert((*key).to_owned());
            }
            for (k, v) in github_env_vars(gh_dir) {
                unset.remove(&k);
                set.insert(k, v);
            }
        }

        if let Some(name) = non_empty_trimmed(account.git_author_name.as_deref()) {
            set.insert("GIT_AUTHOR_NAME".to_owned(), name.to_owned());
            set.insert("GIT_COMMITTER_NAME".to_owned(), name.to_owned());
        }
        if let Some(email) = non_empty_trimmed(account.git_author_email.as_deref()) {
            set.insert("GIT_AUTHOR_EMAIL".to_owned(), email.to_owned());
            set.insert("GIT_COMMITTER_EMAIL".to_owned(), email.to_owned());
        }
        if let Some(ssh) = non_empty_trimmed(account.ssh_command.as_deref()) {
            set.insert("GIT_SSH_COMMAND".to_owned(), ssh.to_owned());
        }

        // Never hang waiting for interactive git credential prompts inside agent turns.
        set.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());

        if let Some(dir) = temp_dir.filter(|p| !p.as_os_str().is_empty()) {
            let value = dir.to_string_lossy().into_owned();
            set.insert("TMPDIR".to_owned(), value.clone());
            set.insert("TMP".to_owned(), value.clone());
            set.insert("TEMP".to_owned(), value);
        }

        for (k, v) in extra_env {
            unset.remove(k);
            set.insert(k.clone(), v.clone());
        }

        if let Some(home) = account
            .home_dir
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
        {
            for (k, v) in account.provider.home_env_vars(home) {
                unset.remove(&k);
                set.insert(k, v);
            }
        }

        if let Some(home) = &account.managed_home {
            let home = home.to_string_lossy();
            for (key, value) in [
                ("HOME", home.to_string()),
                ("XDG_CONFIG_HOME", format!("{home}/.config")),
                ("XDG_CACHE_HOME", format!("{home}/.cache")),
                ("XDG_DATA_HOME", format!("{home}/.local/share")),
                ("XDG_STATE_HOME", format!("{home}/.local/state")),
            ] {
                unset.remove(key);
                set.insert(key.to_owned(), value);
            }
        }

        Self { unset, set }
    }

    pub fn apply_to_std_command(&self, cmd: &mut std::process::Command) {
        for key in &self.unset {
            cmd.env_remove(key);
        }
        for (key, value) in &self.set {
            cmd.env(key, value);
        }
    }

    pub fn apply_to_tokio_command(&self, cmd: &mut tokio::process::Command) {
        for key in &self.unset {
            cmd.env_remove(key);
        }
        for (key, value) in &self.set {
            cmd.env(key, value);
        }
    }
}

fn non_empty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}
