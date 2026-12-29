use std::{ffi::OsStr, path::Path, process::Command};

/// Common policy for Git processes started by the host. Agent shells run separately.
#[derive(Default)]
pub(crate) struct GitCmd<'a> {
    repo: Option<&'a Path>,
    ssh: Option<&'a str>,
    isolated: bool,
}

impl<'a> GitCmd<'a> {
    pub(crate) fn at(repo: &'a Path) -> Self {
        Self {
            repo: Some(repo),
            ..Self::default()
        }
    }

    pub(crate) fn ssh(mut self, ssh: Option<&'a str>) -> Self {
        self.ssh = ssh.map(str::trim).filter(|s| !s.is_empty());
        self
    }

    pub(crate) fn isolated(mut self) -> Self {
        self.isolated = true;
        self
    }

    pub(crate) fn command(self) -> Command {
        let mut cmd = Command::new("git");
        if self.isolated {
            for key in std::env::vars_os().map(|(key, _)| key) {
                if key.to_string_lossy().starts_with("GIT_") {
                    cmd.env_remove(key);
                }
            }
            cmd.env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null");
        }
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .args(["-c", "core.hooksPath=/dev/null"]);
        if let Some(repo) = self.repo {
            cmd.arg("-C").arg(repo);
        }
        if let Some(ssh) = self.ssh {
            cmd.env("GIT_SSH_COMMAND", ssh);
        }
        cmd
    }

    /// Separate positional data from options. For revision commands such as
    /// checkout, Git instead requires the revision before the path separator.
    pub(crate) fn with_operands(
        self,
        options: &[&str],
        operands: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Command {
        let mut cmd = self.command();
        cmd.args(options).arg("--").args(operands);
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn suppresses_repository_hooks_and_treats_option_like_paths_as_data() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let git = || GitCmd::at(repo).isolated();
        let mut init = git().command();
        assert!(
            init.get_envs()
                .any(|(key, value)| key == "GIT_TERMINAL_PROMPT" && value == Some(OsStr::new("0")))
        );
        assert!(init.args(["init", "-q"]).status().unwrap().success());
        let hooks = repo.join("custom-hooks");
        fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        fs::write(&hook, "#!/bin/sh\ntouch hook-ran\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            git()
                .command()
                .args(["config", "core.hooksPath", "custom-hooks"])
                .status()
                .unwrap()
                .success()
        );
        fs::write(repo.join("--all"), "file").unwrap();
        fs::write(repo.join("other"), "unrelated").unwrap();
        assert!(
            git()
                .with_operands(&["add"], ["--all"])
                .status()
                .unwrap()
                .success()
        );
        let tracked = git().command().arg("ls-files").output().unwrap();
        assert_eq!(tracked.stdout, b"--all\n");
        let result = git()
            .command()
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "test",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!repo.join("hook-ran").exists());
    }
}
