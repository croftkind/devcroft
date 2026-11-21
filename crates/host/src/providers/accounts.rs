use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderDriver {
    Codex,
    Claude,
    Antigravity,
    Scripted,
}

impl ProviderDriver {
    pub fn credential_env_unset_list(self) -> &'static [&'static str] {
        const CODEX_UNSET: &[&str] = &[
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "OPENAI_ORGANIZATION",
            "OPENAI_PROJECT",
            "OPENAI_BASE_URL",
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
        ];
        match self {
            ProviderDriver::Codex => CODEX_UNSET,
            ProviderDriver::Claude => CLAUDE_UNSET,
            ProviderDriver::Antigravity | ProviderDriver::Scripted => &[],
        }
    }

    pub fn home_env_vars(self, profile_home: &Path) -> Vec<(String, String)> {
        let home_str = profile_home.to_string_lossy().into_owned();
        match self {
            ProviderDriver::Codex => vec![("CODEX_HOME".to_owned(), home_str)],
            ProviderDriver::Claude => vec![
                ("CLAUDE_CONFIG_DIR".to_owned(), home_str),
                (
                    "ANTHROPIC_CONFIG_DIR".to_owned(),
                    profile_home
                        .join("anthropic")
                        .to_string_lossy()
                        .into_owned(),
                ),
            ],
            ProviderDriver::Antigravity | ProviderDriver::Scripted => Vec::new(),
        }
    }
}

pub fn github_env_vars(gh_config_dir: &Path) -> Vec<(String, String)> {
    vec![(
        "GH_CONFIG_DIR".to_owned(),
        gh_config_dir.to_string_lossy().into_owned(),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_and_claude_env_isolation_rules_match_v1_contract() {
        let tmp = Path::new("/tmp/devcroft-next-profile");
        let codex_env = ProviderDriver::Codex.home_env_vars(tmp);
        assert_eq!(
            codex_env,
            vec![("CODEX_HOME".into(), "/tmp/devcroft-next-profile".into())]
        );
        assert!(
            ProviderDriver::Codex
                .credential_env_unset_list()
                .contains(&"OPENAI_API_KEY")
        );

        let claude_env = ProviderDriver::Claude.home_env_vars(tmp);
        assert_eq!(claude_env[0].0, "CLAUDE_CONFIG_DIR");
        assert_eq!(claude_env[1].0, "ANTHROPIC_CONFIG_DIR");
        assert!(
            ProviderDriver::Claude
                .credential_env_unset_list()
                .contains(&"CLAUDE_CODE_OAUTH_TOKEN")
        );
    }
}
