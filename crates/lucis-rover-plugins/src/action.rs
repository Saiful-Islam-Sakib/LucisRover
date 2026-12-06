//! Script actions: deciding when they apply, expanding `{…}` tokens and building the command.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::manifest::{Action, Mode, Targets, ext_matches};

/// A selected item (path and whether it's a folder).
#[derive(Debug, Clone)]
pub struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Whether `action` can run on `items`; `items` is empty for a folder background.
pub fn applies(action: &Action, items: &[Item]) -> bool {
    match action.targets {
        Targets::None => true,
        _ if items.is_empty() => false,
        Targets::Files => items.iter().all(|i| !i.is_dir && ext_ok(action, i)),
        Targets::Folders => items.iter().all(|i| i.is_dir),
        Targets::Any => items.iter().all(|i| i.is_dir || ext_ok(action, i)),
    }
}

fn ext_ok(action: &Action, item: &Item) -> bool {
    let name = item
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    ext_matches(&action.extensions, &name)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Expands the argument template for one run. `dir` is the current folder.
pub fn expand(template: &[String], items: &[Item], dir: &Path, plugin: &Path) -> Vec<String> {
    let first = items.first();
    let name = first
        .and_then(|i| i.path.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((st, e)) if !st.is_empty() && !first.is_some_and(|i| i.is_dir) => {
            (st.to_owned(), e.to_owned())
        }
        _ => (name.clone(), String::new()),
    };
    let path = first.map(|i| s(&i.path)).unwrap_or_else(|| s(dir));
    let mut out = Vec::new();
    for t in template {
        if t == "{paths}" {
            if items.is_empty() {
                out.push(s(dir));
            } else {
                out.extend(items.iter().map(|i| s(&i.path)));
            }
            continue;
        }
        let joined = if items.is_empty() {
            format!("\"{}\"", s(dir))
        } else {
            items
                .iter()
                .map(|i| format!("\"{}\"", s(&i.path)))
                .collect::<Vec<_>>()
                .join(" ")
        };
        out.push(
            t.replace("{paths}", &joined)
                .replace("{path}", &path)
                .replace("{dir}", &s(dir))
                .replace("{name}", &name)
                .replace("{stem}", &stem)
                .replace("{ext}", &ext)
                .replace("{plugin}", &s(plugin)),
        );
    }
    out
}

/// Finds a bare program name on PATH, trying PATHEXT extensions (so `code` finds `code.cmd`,
/// which `Command` alone wouldn't).
pub fn which(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains(['\\', '/']) {
        return None;
    }
    let exts: Vec<String> = if Path::new(name).extension().is_some() {
        vec![String::new()]
    } else {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        exts.iter()
            .map(|e| dir.join(format!("{name}{e}")))
            .find(|p| p.is_file())
    })
}

/// One process to start.
#[derive(Debug, Clone)]
pub struct Run {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

impl Run {
    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.args).current_dir(&self.cwd);
        if self.program == Path::new("powershell.exe") {
            // PowerShell 7's module path breaks Windows PowerShell's built-in cmdlets.
            c.env_remove("PSModulePath");
        }
        c
    }
}

/// The processes to start for `action` (one, or one per item in `each` mode).
pub fn plan(action: &Action, items: &[Item], dir: &Path, plugin: &Path) -> Vec<Run> {
    let default_args = ["{paths}".to_owned()];
    let template: &[String] = action.args.as_deref().unwrap_or(&default_args);
    let batches: Vec<&[Item]> = match action.mode {
        Mode::Each if items.len() > 1 => items.chunks(1).collect(),
        _ => vec![items],
    };
    batches
        .into_iter()
        .map(|batch| {
            let mut args = expand(template, batch, dir, plugin);
            let program = if let Some(ps) = &action.powershell {
                let mut pre = vec![
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-File".to_owned(),
                    s(&plugin.join(ps)),
                ];
                pre.append(&mut args);
                args = pre;
                PathBuf::from("powershell.exe")
            } else {
                let run = action.run.as_deref().unwrap_or_default();
                let local = plugin.join(run);
                if (run.contains('\\') || run.contains('/') || local.is_file())
                    && !Path::new(run).is_absolute()
                {
                    local
                } else {
                    which(run).unwrap_or_else(|| PathBuf::from(run))
                }
            };
            Run {
                program,
                args,
                cwd: dir.to_path_buf(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;

    fn action(extra: &str) -> Action {
        let m = Manifest::parse(&format!(
            "id = \"p\"\nname = \"P\"\n[[action]]\nid = \"a\"\ntitle = \"A\"\n{extra}"
        ))
        .unwrap();
        m.actions[0].clone()
    }

    fn item(p: &str, is_dir: bool) -> Item {
        Item {
            path: PathBuf::from(p),
            is_dir,
        }
    }

    #[test]
    fn applies_by_target_and_extension() {
        let a = action("run = \"x\"\ntargets = \"files\"\nextensions = [\"png\"]");
        assert!(applies(&a, &[item(r"C:\a.png", false)]));
        assert!(!applies(
            &a,
            &[item(r"C:\a.png", false), item(r"C:\b.txt", false)]
        ));
        assert!(!applies(&a, &[item(r"C:\d", true)]));
        assert!(!applies(&a, &[]));
        let n = action("run = \"x\"\ntargets = \"none\"");
        assert!(applies(&n, &[]));
    }

    #[test]
    fn expands_tokens() {
        let items = [
            item(r"C:\w\photo.big.png", false),
            item(r"C:\w\b.txt", false),
        ];
        let t: Vec<String> = [
            "-n",
            "{paths}",
            "{name}|{stem}|{ext}",
            "--dir={dir}",
            "x {paths}",
        ]
        .map(String::from)
        .to_vec();
        let out = expand(&t, &items, Path::new(r"C:\w"), Path::new(r"C:\p"));
        assert_eq!(
            out,
            [
                "-n",
                r"C:\w\photo.big.png",
                r"C:\w\b.txt",
                "photo.big.png|photo.big|png",
                r"--dir=C:\w",
                r#"x "C:\w\photo.big.png" "C:\w\b.txt""#,
            ]
        );
    }

    #[test]
    fn plans_each_and_powershell() {
        let a = action("powershell = \"go.ps1\"\nmode = \"each\"");
        let items = [item(r"C:\a", true), item(r"C:\b", true)];
        let runs = plan(&a, &items, Path::new(r"C:\"), Path::new(r"C:\plug"));
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].program, PathBuf::from("powershell.exe"));
        assert_eq!(runs[1].args.last().unwrap(), r"C:\b");
        assert_eq!(runs[0].args[4], r"C:\plug\go.ps1");
    }
}
