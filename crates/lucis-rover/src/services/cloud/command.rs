use std::{ffi::OsString, process::Command, sync::atomic::AtomicBool, time::Duration};

use crate::platform::process::{MAX_OUTPUT, RunError, capture, capture_mutation};

use super::clean_error;

pub(super) fn read(
    mut cmd: Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    let out = capture(&mut cmd, timeout, cancel, MAX_OUTPUT).map_err(|error| match error {
        RunError::Start { source, .. } => format!("Couldn't start rclone: {source}"),
        RunError::TimedOut => "The server didn't answer in time.".into(),
        other => other.to_string(),
    })?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(clean_error(if out.stderr.trim().is_empty() {
            &out.stdout
        } else {
            &out.stderr
        }))
    }
}

#[derive(Debug)]
pub(super) struct Reply {
    pub stdout: String,
    pub warning: Option<String>,
}

pub(super) fn isolate_environment(command: &mut Command, names: impl Iterator<Item = OsString>) {
    for name in names {
        if name
            .as_encoded_bytes()
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"RCLONE_"))
        {
            command.env_remove(name);
        }
    }
}

pub(super) fn mutate(cmd: Command) -> Result<Reply, String> {
    mutate_with_limit(cmd, MAX_OUTPUT)
}

fn mutate_with_limit(mut cmd: Command, max_output: usize) -> Result<Reply, String> {
    let result = capture_mutation(&mut cmd, max_output).map_err(|error| match error {
        RunError::Start { source, .. } => format!(
            "Couldn't start rclone: {source}. This command was not started; earlier configuration steps may have run."
        ),
        error => format!(
            "Cloud configuration completion is unconfirmed: {error}. Configuration may have changed; do not retry automatically."
        ),
    })?;
    let stdout = String::from_utf8_lossy(&result.output.stdout);
    let stderr = String::from_utf8_lossy(&result.output.stderr);
    if !result.output.status.success() {
        let detail = clean_error(if stderr.trim().is_empty() {
            &stdout
        } else {
            &stderr
        });
        return Err(format!(
            "rclone configuration failed ({}): {detail}. {}Configuration may have changed; do not retry automatically.",
            result.output.status,
            if result.truncated {
                "Output was truncated. "
            } else {
                ""
            },
        ));
    }
    if result.truncated {
        return Err(
            "rclone finished, but its output was truncated and configuration acknowledgment is unconfirmed. Configuration may have changed; do not retry automatically."
                .into(),
        );
    }
    Ok(Reply {
        stdout: stdout.into_owned(),
        warning: (!stderr.trim().is_empty()).then(|| clean_error(&stderr)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, fs, io::Write, path::PathBuf};

    const CHILD: &str = "LUCIS_ROVER_CLOUD_COMMAND_CHILD";

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "lucis-cloud-command-{:032x}",
                windows::core::GUID::new().unwrap().to_u128()
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn command(&self, mode: &str) -> Command {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "services::cloud::command::tests::owned_command_child",
                    "--nocapture",
                ])
                .env(CHILD, &self.0)
                .env("LUCIS_ROVER_CLOUD_COMMAND_MODE", mode);
            command
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let marker = self.0.join("completed");
            if marker.exists() {
                fs::remove_file(marker).unwrap();
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }

    #[test]
    fn mutations_drain_excess_output_and_finish_before_reporting_truncated_acknowledgment() {
        let fixture = Fixture::new();
        let error = mutate_with_limit(fixture.command("overflow"), 64).unwrap_err();
        assert!(error.contains("truncated"), "{error}");
        assert!(error.contains("unconfirmed"), "{error}");
        assert_eq!(fs::read(fixture.0.join("completed")).unwrap(), b"complete");
    }

    #[test]
    fn mutations_preserve_nonzero_partial_effects_and_successful_actual_exit() {
        let fixture = Fixture::new();
        let error = mutate_with_limit(fixture.command("failure"), 4096).unwrap_err();
        assert!(error.contains("owned configuration failure"), "{error}");
        assert!(error.contains("7"), "{error}");
        assert!(error.contains("may have changed"), "{error}");
        assert_eq!(fs::read(fixture.0.join("completed")).unwrap(), b"complete");
        fs::remove_file(fixture.0.join("completed")).unwrap();
        let output = mutate_with_limit(fixture.command("success"), 4096).unwrap();
        assert!(output.stdout.contains("owned configuration acknowledgment"));
        assert_eq!(fs::read(fixture.0.join("completed")).unwrap(), b"complete");
    }

    #[test]
    fn mutation_start_failure_does_not_claim_that_earlier_steps_were_unstarted() {
        let fixture = Fixture::new();
        let error =
            mutate_with_limit(Command::new(fixture.0.join("absent-rclone.exe")), 64).unwrap_err();
        assert!(error.contains("This command was not started"), "{error}");
        assert!(
            error.contains("earlier configuration steps may have run"),
            "{error}"
        );
        assert!(!fixture.0.join("completed").exists());
    }

    #[test]
    fn successful_mutations_retain_diagnostics_and_isolate_only_command_local_rclone_overrides() {
        let fixture = Fixture::new();
        let reply = mutate_with_limit(fixture.command("warning"), 4096).unwrap();
        assert!(
            reply
                .warning
                .as_deref()
                .unwrap()
                .contains("owned configuration diagnostic")
        );
        assert_eq!(fs::read(fixture.0.join("completed")).unwrap(), b"complete");
        let mut command = Command::new("owned-not-started.exe");
        isolate_environment(
            &mut command,
            [
                "RCLONE_CONFIG_PASS",
                "rclone_config_mp010203_host",
                "RCLONE_CONFIG",
                "RCLONE_SFTP_HOST",
                "PATH",
                "AWS_PROFILE",
            ]
            .into_iter()
            .map(OsString::from),
        );
        command.env("RCLONE_CONFIG_PASS", "owned-placeholder-not-a-credential");
        let env: BTreeMap<_, _> = command
            .get_envs()
            .map(|(key, value)| (key.to_owned(), value.map(OsString::from)))
            .collect();
        assert_eq!(
            env.get(&OsString::from("rclone_config_mp010203_host")),
            Some(&None)
        );
        assert_eq!(env.get(&OsString::from("RCLONE_CONFIG")), Some(&None));
        assert_eq!(env.get(&OsString::from("RCLONE_SFTP_HOST")), Some(&None));
        assert_eq!(
            env.get(&OsString::from("RCLONE_CONFIG_PASS")),
            Some(&Some(OsString::from("owned-placeholder-not-a-credential")))
        );
        assert!(!env.contains_key(&OsString::from("PATH")));
        assert!(!env.contains_key(&OsString::from("AWS_PROFILE")));
    }

    #[test]
    fn owned_command_child() {
        let Some(root) = std::env::var_os(CHILD) else {
            return;
        };
        let root = PathBuf::from(root);
        assert!(
            root.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("lucis-cloud-command-")
        );
        let mode = std::env::var("LUCIS_ROVER_CLOUD_COMMAND_MODE").unwrap();
        if mode == "overflow" {
            let mut stdout = std::io::stdout().lock();
            for _ in 0..1024 {
                stdout.write_all(b"owned bounded output\n").unwrap();
            }
            stdout.flush().unwrap();
        } else if mode == "failure" {
            eprintln!("owned configuration failure");
        } else {
            println!("owned configuration acknowledgment");
            if mode == "warning" {
                eprintln!("owned configuration diagnostic");
            }
        }
        fs::write(root.join("completed"), b"complete").unwrap();
        std::process::exit(if mode == "failure" { 7 } else { 0 });
    }
}
