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
    OpenCode,
    Scripted,
}

impl ProviderDriver {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
            Self::OpenCode => "opencode",
            Self::Scripted => "scripted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "antigravity" => Some(Self::Antigravity),
            "opencode" => Some(Self::OpenCode),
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
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
        ];
        const ANTIGRAVITY_UNSET: &[&str] = &[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "ANTIGRAVITY_API_KEY",
            "GEMINI_HOME",
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        ];
        const OPENCODE_UNSET: &[&str] = &[
            "OPENCODE_API_KEY",
            "OPENCODE_ZEN_API_KEY",
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_DIR",
            "OPENCODE_CONFIG_CONTENT",
            "OPENCODE_PERMISSION",
            "OPENROUTER_API_KEY",
            "GROQ_API_KEY",
            "MISTRAL_API_KEY",
            "XAI_API_KEY",
            "DEEPSEEK_API_KEY",
            "CEREBRAS_API_KEY",
            "TOGETHER_API_KEY",
            "PERPLEXITY_API_KEY",
            "ZHIPU_API_KEY",
        ];
        match self {
            Self::Codex => CODEX_UNSET,
            Self::Claude => CLAUDE_UNSET,
            Self::Antigravity => ANTIGRAVITY_UNSET,
            Self::OpenCode => OPENCODE_UNSET,
            Self::Scripted => &[],
        }
    }

    pub fn home_env_vars(self, profile_home: &Path) -> Vec<(String, String)> {
        let home_str = profile_home.to_string_lossy().into_owned();
        match self {
            Self::Codex => vec![("CODEX_HOME".to_owned(), home_str)],
            Self::Claude => vec![
                ("CLAUDE_CONFIG_DIR".to_owned(), home_str.clone()),
                ("CLAUDE_SECURESTORAGE_CONFIG_DIR".to_owned(), home_str),
                (
                    "ANTHROPIC_CONFIG_DIR".to_owned(),
                    profile_home
                        .join("anthropic")
                        .to_string_lossy()
                        .into_owned(),
                ),
            ],
            Self::Antigravity => vec![
                ("HOME".to_owned(), home_str),
                // Antigravity's default Keychain item is shared across profile homes.
                (
                    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(),
                    "1".to_owned(),
                ),
            ],
            Self::OpenCode => vec![
                ("HOME".to_owned(), home_str.clone()),
                ("XDG_CONFIG_HOME".to_owned(), format!("{home_str}/.config")),
                ("XDG_CACHE_HOME".to_owned(), format!("{home_str}/.cache")),
                (
                    "XDG_DATA_HOME".to_owned(),
                    format!("{home_str}/.local/share"),
                ),
                (
                    "XDG_STATE_HOME".to_owned(),
                    format!("{home_str}/.local/state"),
                ),
            ],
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

const GITHUB_CREDENTIAL_UNSET: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// Host-routing environment variables scrubbed from child agent and terminal subprocesses so
/// self-hosting commands and nested dev/test runs inside Devcroft never accidentally target
/// the running daily-driver host.
pub const DEVCROFT_HOST_ENV_VARS: &[&str] = &[
    "DEVCROFT_DATA_DIR",
    "DEVCROFT_CONFIG_DIR",
    "DEVCROFT_HOST",
    "DEVCROFT_DEV",
];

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
    pub github_host: Option<String>,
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
            github_host: None,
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
    pub fn build(account: &ProfileAccountConfig, extra_env: &BTreeMap<String, String>) -> Self {
        let mut unset = BTreeSet::new();
        let mut set = BTreeMap::new();

        // Always scrub ambient credentials for all providers so cross-provider keys
        // in the user's shell never leak into an agent subprocess.
        for driver in [
            ProviderDriver::Codex,
            ProviderDriver::Claude,
            ProviderDriver::Antigravity,
            ProviderDriver::OpenCode,
        ] {
            for key in driver.credential_env_unset_list() {
                unset.insert((*key).to_owned());
            }
        }
        for key in DEVCROFT_HOST_ENV_VARS {
            unset.insert((*key).to_owned());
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

        if let Some(host) = non_empty_trimmed(account.github_host.as_deref()) {
            unset.remove("GH_HOST");
            set.insert("GH_HOST".to_owned(), host.to_owned());
        } else if account
            .gh_config_dir
            .as_ref()
            .is_some_and(|p| !p.as_os_str().is_empty())
        {
            unset.remove("GH_HOST");
            set.insert("GH_HOST".to_owned(), "github.com".to_owned());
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
            let expanded = expand_ssh_command_for_current_home(ssh);
            set.insert("GIT_SSH_COMMAND".to_owned(), expanded);
        }

        // Never hang waiting for interactive git credential prompts inside agent turns.
        set.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());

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
            if account.provider == ProviderDriver::Antigravity {
                // Let Antigravity resolve .gemini from the isolated HOME.
                set.remove("GEMINI_HOME");
                unset.insert("GEMINI_HOME".to_owned());
            }
        }

        if let Some(home) = &account.managed_home {
            // Preserve the user's real OpenPGP keyring and local developer toolchains before
            // isolating home directories so GPG signing, mise shims, and cargo/rustup keep working.
            if !set.contains_key("GNUPGHOME")
                && let Some(gnupg_home) = real_user_gnupg_home()
            {
                unset.remove("GNUPGHOME");
                set.insert(
                    "GNUPGHOME".to_owned(),
                    gnupg_home.to_string_lossy().into_owned(),
                );
            }
            let real_home = real_user_home();
            if let Some(real_home) = &real_home {
                preserve_real_tool_dirs(real_home, &mut unset, &mut set);
            }
            #[cfg(target_os = "macos")]
            let login_home = if account.provider == ProviderDriver::Claude {
                // Claude keys credentials by its config directory, but the macOS
                // Keychain helper needs the login home even if Devcroft was
                // itself launched from another managed provider home.
                set.remove("CFFIXED_USER_HOME");
                unset.insert("CFFIXED_USER_HOME".to_owned());
                macos_login_home().or(real_home)
            } else {
                None
            };
            #[cfg(not(target_os = "macos"))]
            let login_home: Option<PathBuf> = None;
            let process_home = login_home.as_deref().unwrap_or(home);
            let managed = home.to_string_lossy();
            for (key, value) in [
                ("HOME", process_home.to_string_lossy().into_owned()),
                ("XDG_CONFIG_HOME", format!("{managed}/.config")),
                ("XDG_CACHE_HOME", format!("{managed}/.cache")),
                ("XDG_DATA_HOME", format!("{managed}/.local/share")),
                ("XDG_STATE_HOME", format!("{managed}/.local/state")),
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

pub fn expand_tilde_path(raw: &str, home: &Path) -> String {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home.to_string_lossy().into_owned();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let mut out = home.to_string_lossy().into_owned();
        if !out.ends_with('/') {
            out.push('/');
        }
        out.push_str(rest);
        return out;
    }
    trimmed.to_owned()
}

pub fn expand_tilde_path_for_current_home(raw: &str) -> String {
    match real_user_home() {
        Some(home) => expand_tilde_path(raw, &home),
        None => raw.trim().to_owned(),
    }
}

/// Expands `~/` occurrences in a `GIT_SSH_COMMAND` string against `home` so key paths
/// remain valid even when `HOME` is later overridden to a managed provider directory.
pub fn expand_ssh_command_tildes(ssh_cmd: &str, home: &Path) -> String {
    let home_str = home.to_string_lossy();
    let home_str = home_str.trim_end_matches('/');
    let bytes = ssh_cmd.as_bytes();
    let mut out = String::with_capacity(ssh_cmd.len() + 32);
    let mut i = 0;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => {
                quote = None;
                out.push(b as char);
                i += 1;
                continue;
            }
            Some(b'"') if b == b'\\' => {
                if let Some(next_ch) = ssh_cmd[i + 1..].chars().next() {
                    out.push('\\');
                    out.push(next_ch);
                    i += 1 + next_ch.len_utf8();
                    continue;
                }
            }
            None if b == b'\'' || b == b'"' => {
                quote = Some(b);
                out.push(b as char);
                i += 1;
                continue;
            }
            None if b == b'\\' => {
                if let Some(next_ch) = ssh_cmd[i + 1..].chars().next() {
                    out.push('\\');
                    out.push(next_ch);
                    i += 1 + next_ch.len_utf8();
                    continue;
                }
            }
            _ => {}
        }

        if b == b'~' {
            let at_tilde_boundary = i == 0
                || matches!(bytes[i - 1], b' ' | b'\t' | b'=' | b'\'' | b'"')
                || (i >= 2
                    && bytes[i - 2] == b'-'
                    && matches!(bytes[i - 1], b'i' | b'F' | b'S')
                    && (i == 2 || matches!(bytes[i - 3], b' ' | b'\t')));
            let followed_by_slash_or_end =
                i + 1 == bytes.len() || matches!(bytes[i + 1], b'/' | b' ' | b'\t' | b'\'' | b'"');
            if at_tilde_boundary && followed_by_slash_or_end {
                if quote.is_none() && home_str.contains([' ', '\t']) {
                    out.push('\'');
                    out.push_str(&home_str.replace('\'', "'\\''"));
                    out.push('\'');
                } else {
                    out.push_str(home_str);
                }
                i += 1;
                continue;
            }
        }

        let ch = ssh_cmd[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn expand_ssh_command_for_current_home(ssh_cmd: &str) -> String {
    match real_user_home() {
        Some(home) => expand_ssh_command_tildes(ssh_cmd, &home),
        None => ssh_cmd.to_owned(),
    }
}

fn real_user_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
}

#[cfg(target_os = "macos")]
pub fn macos_login_home() -> Option<PathBuf> {
    use std::{ffi::CStr, mem::MaybeUninit, os::unix::ffi::OsStrExt, ptr};

    let mut entry = MaybeUninit::<libc::passwd>::uninit();
    let mut result = ptr::null_mut();
    let mut buffer = [0; 16 * 1024];
    // On success, pw_dir points to a NUL-terminated string in buffer.
    unsafe {
        let status = libc::getpwuid_r(
            libc::geteuid(),
            entry.as_mut_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut result,
        );
        if status != 0 || result.is_null() || (*result).pw_dir.is_null() {
            return None;
        }
        let path = std::ffi::OsStr::from_bytes(CStr::from_ptr((*result).pw_dir).to_bytes());
        Path::new(path).is_absolute().then(|| PathBuf::from(path))
    }
}

fn real_user_gnupg_home() -> Option<PathBuf> {
    std::env::var_os("GNUPGHOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| real_user_home().map(|home| home.join(".gnupg")))
}

fn absolute_env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// mbx reads XDG_CONFIG_HOME on both platforms, including macOS. It has no
/// separate config path override, so the host links just this subdirectory.
pub fn mbx_config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let default = "Library/Application Support";
    #[cfg(not(target_os = "macos"))]
    let default = ".config";
    let root = absolute_env_dir("XDG_CONFIG_HOME")
        .or_else(|| real_user_home().map(|home| home.join(default)))?;
    Some(root.join("mbx"))
}

fn mbx_cache_from_config(dir: &Path) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Settings {
        cache_dir: Option<PathBuf>,
    }
    let config = dir.join("config.toml");
    if !config.is_file() {
        return None;
    }
    let contents = std::fs::read_to_string(config).ok()?;
    toml::from_str::<Settings>(&contents).ok()?.cache_dir
}

fn preserve_real_tool_dirs(
    real_home: &Path,
    unset: &mut BTreeSet<String>,
    set: &mut BTreeMap<String, String>,
) {
    const TOOL_DIRS: &[(&str, &str)] = &[
        ("MISE_DATA_DIR", ".local/share/mise"),
        ("MISE_CONFIG_DIR", ".config/mise"),
        ("MISE_CACHE_DIR", ".cache/mise"),
        ("MISE_STATE_DIR", ".local/state/mise"),
        ("CARGO_HOME", ".cargo"),
        ("RUSTUP_HOME", ".rustup"),
    ];
    for &(env_key, rel_dir) in TOOL_DIRS {
        if set.contains_key(env_key) {
            continue;
        }
        let resolved = std::env::var_os(env_key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let candidate = real_home.join(rel_dir);
                candidate.exists().then_some(candidate)
            });
        if let Some(path) = resolved {
            unset.remove(env_key);
            set.insert(env_key.to_owned(), path.to_string_lossy().into_owned());
        }
    }

    // Pin first-use locations too. Only the original HOME and XDG roots
    // matter here, before managed provider overrides take effect.
    let xdg_cache = absolute_env_dir("XDG_CACHE_HOME").unwrap_or_else(|| real_home.join(".cache"));
    #[cfg(target_os = "macos")]
    let (cache, sccache) = (real_home.join("Library/Caches"), "Mozilla.sccache");
    #[cfg(not(target_os = "macos"))]
    let (cache, sccache) = (&xdg_cache, "sccache");

    for (key, default) in [
        ("MBX_CACHE_DIR", cache.join("mbx")),
        ("SCCACHE_DIR", cache.join(sccache)),
        ("ZIG_GLOBAL_CACHE_DIR", xdg_cache.join("zig")),
    ] {
        if set.contains_key(key) {
            continue;
        }
        // An injected MBX_CACHE_DIR would mask cache_dir in the shared config.
        let mut path = std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        if key == "MBX_CACHE_DIR" && path.is_none() {
            path = mbx_config_dir().and_then(|dir| mbx_cache_from_config(&dir));
        }
        unset.remove(key);
        set.insert(
            key.to_owned(),
            path.unwrap_or(default).to_string_lossy().into_owned(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_tilde_in_ssh_command_variants() {
        let home = Path::new("/Users/ada");
        assert_eq!(
            expand_ssh_command_tildes("ssh -i ~/.ssh/id_work -o IdentitiesOnly=yes", home),
            "ssh -i /Users/ada/.ssh/id_work -o IdentitiesOnly=yes"
        );
        assert_eq!(
            expand_ssh_command_tildes("ssh -i~/.ssh/id_work -F ~/.ssh/config", home),
            "ssh -i/Users/ada/.ssh/id_work -F /Users/ada/.ssh/config"
        );
        assert_eq!(
            expand_ssh_command_tildes("ssh -o IdentityFile=~/.ssh/id_work", home),
            "ssh -o IdentityFile=/Users/ada/.ssh/id_work"
        );
        assert_eq!(
            expand_ssh_command_tildes("ssh -i '~/.ssh/work key'", home),
            "ssh -i '/Users/ada/.ssh/work key'"
        );
        assert_eq!(
            expand_ssh_command_tildes("ssh -i \"~/.ssh/work key\"", home),
            "ssh -i \"/Users/ada/.ssh/work key\""
        );
        // Never touch ~otheruser
        assert_eq!(
            expand_ssh_command_tildes("ssh -i ~other/.ssh/id_work", home),
            "ssh -i ~other/.ssh/id_work"
        );
        // Paths with spaces in $HOME are single-quoted when unquoted.
        let space_home = Path::new("/Users/Ada Lovelace");
        assert_eq!(
            expand_ssh_command_tildes("ssh -i ~/.ssh/id_work", space_home),
            "ssh -i '/Users/Ada Lovelace'/.ssh/id_work"
        );
        // Escaped multibyte UTF-8 characters inside and outside double quotes must not panic.
        assert_eq!(
            expand_ssh_command_tildes(r"ssh -i ~/keys/id_\é -o IdentitiesOnly=yes", home),
            r"ssh -i /Users/ada/keys/id_\é -o IdentitiesOnly=yes"
        );
        assert_eq!(
            expand_ssh_command_tildes(r#"ssh -i "~/keys/id_\é""#, home),
            r#"ssh -i "/Users/ada/keys/id_\é""#
        );
    }

    #[test]
    fn scrubbed_env_preserves_gnupghome_and_defaults_gh_host() {
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.managed_home = Some(PathBuf::from("/tmp/managed-home"));
        account.gh_config_dir = Some(PathBuf::from("/tmp/managed-gh"));

        let env = ScrubbedEnv::build(&account, &BTreeMap::new());
        assert_eq!(
            env.set.get("GH_HOST").map(String::as_str),
            Some("github.com")
        );
        let gnupg_home = env
            .set
            .get("GNUPGHOME")
            .expect("GNUPGHOME preserved when managed_home is set");
        assert!(
            !gnupg_home.starts_with("/tmp/managed-home"),
            "GNUPGHOME must point to real user keyring, not managed_home: {gnupg_home}"
        );
    }

    #[test]
    fn claude_credentials_follow_the_profile_config_directory() {
        let extra_env = BTreeMap::from([
            ("HOME".to_owned(), "/tmp/unrelated-home".to_owned()),
            (
                "CFFIXED_USER_HOME".to_owned(),
                "/tmp/unrelated-home".to_owned(),
            ),
            ("CLAUDE_SECURESTORAGE_CONFIG_DIR".to_owned(), String::new()),
        ]);

        for profile in ["work", "personal"] {
            let home = PathBuf::from(format!("/tmp/{profile}/claude"));
            let config = home.join(".claude");
            let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Claude);
            account.managed_home = Some(home.clone());
            account.home_dir = Some(config.clone());

            let env = ScrubbedEnv::build(&account, &extra_env);
            assert_eq!(env.set["CLAUDE_CONFIG_DIR"], config.to_str().unwrap());
            assert_eq!(
                env.set["CLAUDE_SECURESTORAGE_CONFIG_DIR"],
                env.set["CLAUDE_CONFIG_DIR"]
            );
            assert_eq!(
                env.set["XDG_CONFIG_HOME"],
                home.join(".config").to_str().unwrap()
            );
            #[cfg(target_os = "macos")]
            let expected_home = {
                assert!(env.unset.contains("CFFIXED_USER_HOME"));
                assert!(!env.set.contains_key("CFFIXED_USER_HOME"));
                macos_login_home().or_else(real_user_home).unwrap_or(home)
            };
            #[cfg(not(target_os = "macos"))]
            let expected_home = home;
            assert_eq!(env.set["HOME"], expected_home.to_str().unwrap());
        }
    }

    #[test]
    fn antigravity_forces_file_credentials_under_the_profile_home() {
        let extra_env = BTreeMap::from([
            ("GEMINI_HOME".to_owned(), "/tmp/shared-gemini".to_owned()),
            (
                "AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(),
                "0".to_owned(),
            ),
        ]);
        for profile in ["work", "personal"] {
            let home = PathBuf::from(format!("/tmp/{profile}/antigravity"));
            let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Antigravity);
            account.managed_home = Some(home.clone());
            account.home_dir = Some(home.clone());

            let env = ScrubbedEnv::build(&account, &extra_env);
            assert_eq!(env.set["HOME"], home.to_str().unwrap());
            assert_eq!(env.set["AGY_CLI_FORCE_FILE_TOKEN_STORAGE"], "1");
            assert!(env.unset.contains("GEMINI_HOME"));
            assert!(!env.set.contains_key("GEMINI_HOME"));
        }
    }

    #[test]
    fn scrubbed_env_expands_ssh_command_before_overriding_home() {
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.managed_home = Some(PathBuf::from("/tmp/managed-home"));
        account.ssh_command = Some("ssh -i ~/.ssh/id_work -o IdentitiesOnly=yes".to_owned());
        account.gh_config_dir = Some(PathBuf::from("/tmp/managed-gh"));
        account.github_host = Some("github.corp.example".to_owned());

        let env = ScrubbedEnv::build(&account, &BTreeMap::new());
        assert_eq!(
            env.set.get("HOME").map(String::as_str),
            Some("/tmp/managed-home")
        );
        let ssh_val = env.set.get("GIT_SSH_COMMAND").expect("GIT_SSH_COMMAND set");
        assert!(
            !ssh_val.contains("~/"),
            "expected tilde expanded, got: {ssh_val}"
        );
        assert!(
            !ssh_val.contains("/tmp/managed-home"),
            "must expand against real HOME, not managed_home: {ssh_val}"
        );
        assert_eq!(
            env.set.get("GH_CONFIG_DIR").map(String::as_str),
            Some("/tmp/managed-gh")
        );
        assert_eq!(
            env.set.get("GH_HOST").map(String::as_str),
            Some("github.corp.example")
        );
        assert!(env.unset.contains("GH_TOKEN"));
        assert!(env.unset.contains("GITHUB_TOKEN"));
        assert!(env.unset.contains("GH_ENTERPRISE_TOKEN"));
        assert!(env.unset.contains("GITHUB_ENTERPRISE_TOKEN"));
        for host_var in DEVCROFT_HOST_ENV_VARS {
            assert!(
                env.unset.contains(*host_var),
                "expected {host_var} to be scrubbed"
            );
        }
    }

    #[test]
    fn managed_providers_share_build_dirs_and_keep_private_xdg_roots() {
        // Give this test a clean host environment without mutating other tests.
        let Some(home) = std::env::var_os("DEVCROFT_TEST_BUILD_HOME") else {
            let temp = tempfile::tempdir().unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", std::thread::current().name().unwrap()])
                .env("DEVCROFT_TEST_BUILD_HOME", temp.path())
                .env("HOME", temp.path())
                .env("XDG_CONFIG_HOME", temp.path().join("config"))
                .env("XDG_CACHE_HOME", temp.path().join("cache"))
                .env_remove("MBX_CACHE_DIR")
                .env_remove("SCCACHE_DIR")
                .env_remove("ZIG_GLOBAL_CACHE_DIR");
            assert!(child.status().unwrap().success());
            let config = temp.path().join("config/mbx");
            std::fs::create_dir_all(&config).unwrap();
            std::fs::write(config.join("config.toml"), "cache_dir = '/custom/shared'").unwrap();
            assert!(child.status().unwrap().success());

            // Host overrides take precedence over the shared config.
            child
                .env("MBX_CACHE_DIR", "/host/mbx")
                .env("SCCACHE_DIR", "/host/sccache")
                .env("ZIG_GLOBAL_CACHE_DIR", "/host/zig");
            assert!(child.status().unwrap().success());
            return;
        };

        let home = PathBuf::from(home);
        assert_eq!(real_user_home().unwrap(), home);
        let config = home.join("config/mbx");
        assert_eq!(mbx_config_dir().unwrap(), config);
        #[cfg(target_os = "macos")]
        let (cache, sccache) = (home.join("Library/Caches"), "Mozilla.sccache");
        #[cfg(not(target_os = "macos"))]
        let (cache, sccache) = (home.join("cache"), "sccache");
        let mbx = if config.exists() {
            PathBuf::from("/custom/shared")
        } else {
            cache.join("mbx")
        };
        let expected = |key, default| std::env::var_os(key).map(PathBuf::from).unwrap_or(default);
        for driver in [
            ProviderDriver::Codex,
            ProviderDriver::Claude,
            ProviderDriver::Antigravity,
            ProviderDriver::OpenCode,
        ] {
            let managed = home.join(driver.as_str());
            let mut account = ProfileAccountConfig::for_driver(driver);
            account.managed_home = Some(managed.clone());
            account.home_dir = Some(managed.clone());
            let env = ScrubbedEnv::build(&account, &BTreeMap::new());
            for (key, path) in [
                ("MBX_CACHE_DIR", expected("MBX_CACHE_DIR", mbx.clone())),
                ("SCCACHE_DIR", expected("SCCACHE_DIR", cache.join(sccache))),
                (
                    "ZIG_GLOBAL_CACHE_DIR",
                    expected("ZIG_GLOBAL_CACHE_DIR", home.join("cache/zig")),
                ),
                ("XDG_CACHE_HOME", managed.join(".cache")),
                ("XDG_CONFIG_HOME", managed.join(".config")),
            ] {
                assert_eq!(Path::new(&env.set[key]), path, "{driver:?} {key}");
                assert!(!env.unset.contains(key));
            }
        }
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.managed_home = Some(home.join("codex"));
        let extra = BTreeMap::from([
            ("MBX_CACHE_DIR".into(), "/explicit/mbx".into()),
            ("SCCACHE_DIR".into(), "/explicit/sccache".into()),
            ("ZIG_GLOBAL_CACHE_DIR".into(), "/explicit/zig".into()),
        ]);
        let env = ScrubbedEnv::build(&account, &extra);
        for (key, value) in extra {
            assert_eq!(env.set[&key], value);
        }
    }

    #[test]
    fn preserve_real_tool_dirs_keeps_existing_toolchain_roots() {
        let dir = tempfile::tempdir().unwrap();
        let mise_data = dir.path().join(".local/share/mise");
        let cargo_home = dir.path().join(".cargo");
        std::fs::create_dir_all(&mise_data).unwrap();
        std::fs::create_dir_all(&cargo_home).unwrap();

        let mut unset = BTreeSet::new();
        let mut set = BTreeMap::new();
        preserve_real_tool_dirs(dir.path(), &mut unset, &mut set);

        if std::env::var_os("MISE_DATA_DIR").is_none() {
            assert_eq!(
                set.get("MISE_DATA_DIR").map(String::as_str),
                Some(mise_data.to_string_lossy().as_ref())
            );
        }
        if std::env::var_os("CARGO_HOME").is_none() {
            assert_eq!(
                set.get("CARGO_HOME").map(String::as_str),
                Some(cargo_home.to_string_lossy().as_ref())
            );
        }
    }
}
