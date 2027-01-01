//! Which shells the terminal panel can open, how each one starts and how it changes folder.
//! Detection only checks files; WSL distributions come from the places scan.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

use crate::platform::system_info::{SystemTool, system_tool};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Shell {
    /// PowerShell 7 (`pwsh.exe`).
    Pwsh,
    /// Windows PowerShell 5.1 (`powershell.exe`).
    Powershell,
    Cmd,
    /// Git for Windows' `bash.exe`.
    GitBash,
    /// A WSL distribution, by name.
    Wsl(String),
}

impl Shell {
    /// The name in menus and settings.
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Pwsh => "PowerShell 7".into(),
            Self::Powershell => "Windows PowerShell".into(),
            Self::Cmd => "Command Prompt".into(),
            Self::GitBash => "Git Bash".into(),
            Self::Wsl(name) => format!("{name} (WSL)"),
        }
    }

    /// The short name on a terminal tab.
    pub(crate) fn short(&self) -> &str {
        match self {
            Self::Pwsh => "pwsh",
            Self::Powershell => "powershell",
            Self::Cmd => "cmd",
            Self::GitBash => "bash",
            Self::Wsl(name) => name,
        }
    }
}

/// Where user-installed shells are looked for.
pub(crate) struct Probe {
    pub path: Option<OsString>,
    /// Install roots such as `%ProgramFiles%` and `%LOCALAPPDATA%\Programs`.
    pub roots: Vec<PathBuf>,
}

impl Probe {
    pub(crate) fn from_env() -> Self {
        let mut roots: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(local).join("Programs"));
        }
        roots.retain(|root| root.is_absolute());
        roots.dedup();
        Self {
            path: std::env::var_os("PATH"),
            roots,
        }
    }

    fn path_dirs(&self) -> Vec<PathBuf> {
        self.path
            .as_deref()
            .map(|path| {
                std::env::split_paths(path)
                    .filter(|dir| dir.is_absolute())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// PowerShell 7 on `PATH`, else in its standard install folder.
    fn pwsh(&self, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
        self.path_dirs()
            .into_iter()
            .map(|dir| dir.join("pwsh.exe"))
            .chain(
                self.roots
                    .iter()
                    .map(|root| root.join(r"PowerShell\7\pwsh.exe")),
            )
            .find(|exe| exists(exe))
    }

    /// Git for Windows' `bin\bash.exe`, next to a `git.exe` on `PATH` (in `cmd`, `bin` or
    /// `mingw64\bin`), else in its standard install folder. Never WSL's `System32\bash.exe`.
    fn git_bash(&self, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
        self.path_dirs()
            .into_iter()
            .filter(|dir| exists(&dir.join("git.exe")))
            .flat_map(|dir| {
                dir.ancestors()
                    .skip(1)
                    .take(2)
                    .map(|root| root.join(r"bin\bash.exe"))
                    .collect::<Vec<_>>()
            })
            .chain(self.roots.iter().map(|root| root.join(r"Git\bin\bash.exe")))
            .find(|exe| exists(exe))
    }

    /// The installed shells, in menu order (WSL distributions are added by the caller).
    pub(crate) fn detect(&self, exists: &dyn Fn(&Path) -> bool) -> Vec<Shell> {
        let mut shells = Vec::new();
        if self.pwsh(exists).is_some() {
            shells.push(Shell::Pwsh);
        }
        if system_tool(SystemTool::PowerShell).is_ok_and(|exe| exists(&exe)) {
            shells.push(Shell::Powershell);
        }
        if system_tool(SystemTool::Cmd).is_ok_and(|exe| exists(&exe)) {
            shells.push(Shell::Cmd);
        }
        if self.git_bash(exists).is_some() {
            shells.push(Shell::GitBash);
        }
        shells
    }

    /// The program for `shell`; `None` means the default: PowerShell 7, else Windows PowerShell.
    pub(crate) fn program(
        &self,
        shell: Option<&Shell>,
        exists: &dyn Fn(&Path) -> bool,
    ) -> Result<(Shell, PathBuf), String> {
        let missing = |shell: &Shell| format!("{} isn't installed.", shell.label());
        let shell = match shell {
            Some(shell) => shell.clone(),
            None if self.pwsh(exists).is_some() => Shell::Pwsh,
            None => Shell::Powershell,
        };
        let program = match &shell {
            Shell::Pwsh => self.pwsh(exists).ok_or_else(|| missing(&shell))?,
            Shell::Powershell => system_tool(SystemTool::PowerShell)?,
            Shell::Cmd => system_tool(SystemTool::Cmd)?,
            Shell::GitBash => self.git_bash(exists).ok_or_else(|| missing(&shell))?,
            Shell::Wsl(_) => system_tool(SystemTool::Wsl)?,
        };
        Ok((shell, program))
    }
}

/// WSL distributions from the places scan (`\\wsl.localhost\<name>`), without Docker's own.
pub(crate) fn wsl_shells(roots: &[PathBuf]) -> Vec<Shell> {
    let mut names: Vec<String> = roots
        .iter()
        .filter_map(|root| lucis_rover_core::path::wsl_location(root))
        .map(|(name, _)| name)
        .filter(|name| !crate::wsl::internal_distribution(name))
        .collect();
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names.into_iter().map(Shell::Wsl).collect()
}

/// Path text without the `\\?\` prefix, or `None` when it isn't valid Unicode.
fn plain(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    Some(if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(text).to_owned()
    })
}

/// `C:\a\b` as `C:` and `a/b`, for drive paths only.
fn drive_parts(path: &Path) -> Option<(char, String)> {
    let text = plain(path)?;
    let mut chars = text.chars();
    let (Some(letter), Some(':')) = (chars.next(), chars.next()) else {
        return None;
    };
    letter.is_ascii_alphabetic().then(|| {
        let rest = text[2..].trim_start_matches('\\').replace('\\', "/");
        (letter.to_ascii_lowercase(), rest)
    })
}

/// The Linux path of `dir` inside distribution `distro`, when it has one.
fn linux_path(distro: &str, dir: &Path) -> Option<String> {
    match lucis_rover_core::path::wsl_location(dir) {
        Some((name, linux)) => name.eq_ignore_ascii_case(distro).then_some(linux),
        // shortcut: assumes WSL's default `/mnt` automount root; read wsl.conf if users change it.
        None => drive_parts(dir).map(|(letter, rest)| format!("/mnt/{letter}/{rest}")),
    }
}

/// The command that starts `shell` (at `program`) in `cwd`.
pub(crate) fn command(shell: &Shell, program: &Path, cwd: &OsStr) -> CommandBuilder {
    let mut command = CommandBuilder::new(program);
    match shell {
        Shell::Pwsh | Shell::Powershell => command.arg("-NoLogo"),
        Shell::Cmd => {}
        Shell::GitBash => {
            command.args(["--login", "-i"]);
            // Keeps Git Bash's profile from changing to the home folder.
            command.env("CHERE_INVOKING", "1");
        }
        Shell::Wsl(name) => {
            let linux = linux_path(name, Path::new(cwd)).unwrap_or_else(|| "~".into());
            command.args([OsStr::new("-d"), OsStr::new(name), OsStr::new("--cd")]);
            command.arg(linux);
        }
    }
    command.cwd(cwd);
    command
}

/// What to type at `shell`'s prompt to change to `path`.
pub(crate) fn location_command(shell: &Shell, path: &Path) -> Result<String, String> {
    let unsafe_text = |text: &str| text.contains(['\0', '\r', '\n']);
    let refused = || {
        format!(
            "This folder can't be typed safely into {}; the terminal stays where it is.",
            shell.label()
        )
    };
    let single_quoted = |text: String| format!("'{}'", text.replace('\'', r"'\''"));
    let command = match shell {
        Shell::Pwsh | Shell::Powershell => {
            let path = lucis_rover_core::path::os_path(path);
            let path = path
                .to_str()
                .filter(|path| !unsafe_text(path))
                .ok_or_else(refused)?;
            format!("Set-Location -LiteralPath '{}'", path.replace('\'', "''"))
        }
        Shell::Cmd => {
            // cmd expands `%name%` even inside quotes; cmd can't use `\\?\` folders.
            let text = plain(path)
                .filter(|text| !unsafe_text(text) && !text.contains(['%', '"']))
                .ok_or_else(refused)?;
            format!("cd /d \"{text}\"")
        }
        Shell::GitBash => {
            let (letter, rest) = drive_parts(path)
                .filter(|(_, rest)| !unsafe_text(rest))
                .ok_or_else(refused)?;
            format!("cd {}", single_quoted(format!("/{letter}/{rest}")))
        }
        Shell::Wsl(name) => {
            let linux = linux_path(name, path)
                .filter(|linux| !unsafe_text(linux))
                .ok_or_else(refused)?;
            format!("cd {}", single_quoted(linux))
        }
    };
    Ok(command + "\r")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn probe(path: &str, roots: &[&str]) -> Probe {
        Probe {
            path: Some(path.into()),
            roots: roots.iter().map(PathBuf::from).collect(),
        }
    }

    fn files(list: &[&str]) -> impl Fn(&Path) -> bool + use<> {
        let set: HashSet<String> = list.iter().map(|f| f.to_ascii_lowercase()).collect();
        move |path| set.contains(&path.to_string_lossy().to_ascii_lowercase())
    }

    #[test]
    fn finds_pwsh_on_path_then_in_program_files_and_defaults_otherwise() {
        let exists = files(&[r"D:\tools\pwsh.exe", r"C:\PF\PowerShell\7\pwsh.exe"]);
        let p = probe(r"relative;D:\tools", &[r"C:\PF"]);
        assert_eq!(p.pwsh(&exists), Some(PathBuf::from(r"D:\tools\pwsh.exe")));
        let p = probe(r"D:\other", &[r"C:\PF"]);
        assert_eq!(
            p.pwsh(&exists),
            Some(PathBuf::from(r"C:\PF\PowerShell\7\pwsh.exe"))
        );
        let (shell, _) = p.program(None, &exists).unwrap();
        assert_eq!(shell, Shell::Pwsh);
        let none = files(&[]);
        let (shell, program) = probe("", &[]).program(None, &none).unwrap();
        assert_eq!(shell, Shell::Powershell);
        assert_eq!(program, system_tool(SystemTool::PowerShell).unwrap());
        assert!(probe("", &[]).program(Some(&Shell::Pwsh), &none).is_err());
    }

    #[test]
    fn finds_git_bash_beside_git_and_never_wsl_bash() {
        let exists = files(&[
            r"C:\Git\cmd\git.exe",
            r"C:\Git\bin\bash.exe",
            r"C:\Windows\System32\bash.exe",
        ]);
        let p = probe(r"C:\Windows\System32;C:\Git\cmd", &[]);
        assert_eq!(
            p.git_bash(&exists),
            Some(PathBuf::from(r"C:\Git\bin\bash.exe"))
        );
        let nested = files(&[r"E:\G\mingw64\bin\git.exe", r"E:\G\bin\bash.exe"]);
        assert_eq!(
            probe(r"E:\G\mingw64\bin", &[]).git_bash(&nested),
            Some(PathBuf::from(r"E:\G\bin\bash.exe"))
        );
        let installed = files(&[r"C:\PF\Git\bin\bash.exe"]);
        assert_eq!(
            probe(r"C:\Windows\System32", &[r"C:\PF"]).git_bash(&installed),
            Some(PathBuf::from(r"C:\PF\Git\bin\bash.exe"))
        );
        assert_eq!(probe(r"C:\Windows\System32", &[]).git_bash(&exists), None);
    }

    #[test]
    fn detect_lists_only_existing_shells() {
        let cmd = system_tool(SystemTool::Cmd).unwrap();
        let cmd = cmd.to_string_lossy().into_owned();
        let exists = files(&[&cmd]);
        assert_eq!(probe("", &[]).detect(&exists), vec![Shell::Cmd]);
    }

    #[test]
    fn wsl_shells_come_from_places_without_docker() {
        let roots = [
            PathBuf::from(r"\\wsl.localhost\Ubuntu"),
            PathBuf::from(r"\\wsl.localhost\docker-desktop"),
            PathBuf::from(r"C:\not-wsl"),
        ];
        assert_eq!(wsl_shells(&roots), vec![Shell::Wsl("Ubuntu".into())]);
    }

    #[test]
    fn commands_start_each_shell_in_the_folder() {
        let argv = |shell: &Shell, cwd: &str| {
            command(shell, Path::new("prog.exe"), OsStr::new(cwd))
                .get_argv()
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(argv(&Shell::Pwsh, r"C:\x"), ["prog.exe", "-NoLogo"]);
        assert_eq!(argv(&Shell::Cmd, r"C:\x"), ["prog.exe"]);
        assert_eq!(
            argv(&Shell::GitBash, r"C:\x"),
            ["prog.exe", "--login", "-i"]
        );
        let ubuntu = Shell::Wsl("Ubuntu".into());
        assert_eq!(
            argv(&ubuntu, r"\\?\C:\Users\me"),
            ["prog.exe", "-d", "Ubuntu", "--cd", "/mnt/c/Users/me"]
        );
        assert_eq!(
            argv(&ubuntu, r"\\wsl.localhost\Ubuntu\home\me"),
            ["prog.exe", "-d", "Ubuntu", "--cd", "/home/me"]
        );
        assert_eq!(
            argv(&ubuntu, r"\\wsl.localhost\Debian\home"),
            ["prog.exe", "-d", "Ubuntu", "--cd", "~"]
        );
    }

    #[test]
    fn location_commands_quote_for_each_shell() {
        let dir = Path::new(r"C:\O'Connor\a b");
        assert_eq!(
            location_command(&Shell::Pwsh, dir).unwrap(),
            "Set-Location -LiteralPath 'C:\\O''Connor\\a b'\r"
        );
        // A trailing space needs the verbatim form, as before tabs.
        assert_eq!(
            location_command(&Shell::Pwsh, Path::new("C:\\O'Connor\\folder ")).unwrap(),
            "Set-Location -LiteralPath '\\\\?\\C:\\O''Connor\\folder '\r"
        );
        assert_eq!(
            location_command(&Shell::Cmd, Path::new(r"\\?\C:\a & b")).unwrap(),
            "cd /d \"C:\\a & b\"\r"
        );
        assert!(location_command(&Shell::Cmd, Path::new(r"C:\100%path%")).is_err());
        assert_eq!(
            location_command(&Shell::GitBash, dir).unwrap(),
            "cd '/c/O'\\''Connor/a b'\r"
        );
        assert!(location_command(&Shell::GitBash, Path::new(r"\\server\share")).is_err());
        let ubuntu = Shell::Wsl("Ubuntu".into());
        assert_eq!(
            location_command(&ubuntu, Path::new(r"\\wsl.localhost\Ubuntu\srv")).unwrap(),
            "cd '/srv'\r"
        );
        assert!(location_command(&ubuntu, Path::new(r"\\wsl.localhost\Debian\srv")).is_err());
        for shell in [Shell::Pwsh, Shell::Cmd, Shell::GitBash, ubuntu] {
            assert!(location_command(&shell, Path::new("C:\\a\r\nexit")).is_err());
        }
    }
}
