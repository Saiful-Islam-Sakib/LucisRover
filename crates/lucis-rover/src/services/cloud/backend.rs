use std::{collections::BTreeMap, fmt, marker::PhantomData, sync::atomic::AtomicBool};

use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};

use super::{
    Change, Conn, FieldKind, Kind, Rc, Receipt, command::Reply, config_pairs, parse_token, protocol,
};
use protocol::Object;

pub(super) trait Backend {
    fn read(
        &mut self,
        args: &[&str],
        seconds: u64,
        cancel: Option<&AtomicBool>,
    ) -> Result<String, String>;
    fn mutate(&mut self, args: &[&str]) -> Result<Reply, String>;
}

impl Backend for Rc {
    fn read(
        &mut self,
        args: &[&str],
        seconds: u64,
        cancel: Option<&AtomicBool>,
    ) -> Result<String, String> {
        self.run(args, seconds, cancel)
    }

    fn mutate(&mut self, args: &[&str]) -> Result<Reply, String> {
        Rc::mutate(self, args)
    }
}

type Remote = BTreeMap<String, String>;
type Configuration = BTreeMap<String, Remote>;

struct UniqueMap<T>(BTreeMap<String, T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for UniqueMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapVisitor<T> {
            type Value = UniqueMap<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a configuration object with unique names")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut values = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, T>()? {
                    if values.insert(key, value).is_some() {
                        return Err(A::Error::custom("Duplicate configuration name"));
                    }
                }
                Ok(UniqueMap(values))
            }
        }
        deserializer.deserialize_map(MapVisitor(PhantomData))
    }
}

fn configuration(
    backend: &mut impl Backend,
    cancel: Option<&AtomicBool>,
) -> Result<Configuration, String> {
    let output = backend.read(&["config", "dump"], 30, cancel)?;
    let UniqueMap(remotes): UniqueMap<UniqueMap<String>> =
        serde_json::from_str(&output).map_err(|_| {
            "rclone did not return a valid, unambiguous configuration dump. No configuration acknowledgment was inferred."
                .to_owned()
        })?;
    Ok(remotes
        .into_iter()
        .map(|(name, UniqueMap(values))| (name, values))
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Provider {
    name: String,
    options: Vec<Object<OptionSpec>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OptionSpec {
    name: String,
    is_password: bool,
    default_str: String,
    #[serde(rename = "Type")]
    value_type: String,
}

type Options = BTreeMap<String, OptionSpec>;

fn options(
    backend: &mut impl Backend,
    kind: Kind,
    cancel: Option<&AtomicBool>,
) -> Result<Options, String> {
    let output = backend.read(&["config", "providers"], 30, cancel)?;
    let providers: Vec<Object<Provider>> = serde_json::from_str(&output)
        .map_err(|_| "rclone returned invalid provider metadata.".to_owned())?;
    let mut matching = providers
        .into_iter()
        .map(|Object(provider)| provider)
        .filter(|provider| provider.name == kind.rclone_type());
    let provider = matching
        .next()
        .ok_or("rclone did not describe this provider.")?;
    if matching.next().is_some() {
        return Err("rclone returned duplicate provider descriptions.".into());
    }
    let mut options = BTreeMap::new();
    for Object(option) in provider.options {
        if options.insert(option.name.clone(), option).is_some() {
            return Err("rclone returned duplicate configuration options.".into());
        }
    }
    for field in kind
        .fields()
        .iter()
        .filter(|field| field.kind != FieldKind::Secret)
    {
        if options
            .get(field.key)
            .is_some_and(|option| option.is_password)
        {
            return Err("rclone marks a public metadata field as a password. Update the provider mapping before saving it.".into());
        }
    }
    Ok(options)
}

fn pairs(conn: &Conn, values: &BTreeMap<String, String>, update: bool) -> Result<Remote, String> {
    Ok(config_pairs(conn.kind, values, update)?
        .into_iter()
        .filter_map(|pair| {
            pair.split_once('=')
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
        })
        .collect())
}

fn normalized(value: Option<&String>, option: &OptionSpec) -> Result<String, String> {
    let value = value
        .filter(|value| !value.is_empty())
        .unwrap_or(&option.default_str);
    if option.value_type == "bool" {
        return match value.to_ascii_lowercase().as_str() {
            "1" | "t" | "true" => Ok("true".into()),
            "0" | "f" | "false" => Ok("false".into()),
            _ => Err("rclone returned an invalid Boolean configuration value.".into()),
        };
    }
    Ok(value.clone())
}

fn matches_values(remote: &Remote, expected: &Remote, options: &Options) -> Result<bool, String> {
    for (key, value) in expected {
        let option = options
            .get(key)
            .ok_or("rclone did not describe a required configuration option.")?;
        if key == "token" {
            let expected: serde_json::Value =
                serde_json::from_str(value).map_err(|_| "The sign-in token is not valid JSON.")?;
            let actual: serde_json::Value = match remote.get(key) {
                Some(value) => serde_json::from_str(value)
                    .map_err(|_| "The stored sign-in token is not valid JSON.")?,
                None => return Ok(false),
            };
            if expected != actual {
                return Ok(false);
            }
        } else if normalized(remote.get(key), option)? != normalized(Some(value), option)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn expected_remote<'a>(
    before: &'a Configuration,
    previous: &Conn,
    options: &Options,
) -> Result<&'a Remote, String> {
    let remote = before
        .get(&previous.id)
        .ok_or("The saved backend connection is missing. Reconcile it before changing it.")?;
    if remote.get("type").map(String::as_str) != Some(previous.kind.rclone_type())
        || !matches_values(remote, &pairs(previous, &previous.values, true)?, options)?
    {
        return Err("The backend no longer matches the saved connection. Nothing was overwritten; reconcile it first.".into());
    }
    Ok(remote)
}

/// Deletes the remote a failed `config create` left under a fresh ID, and confirms that only it
/// went. Other remotes may change meanwhile (a mounted drive refreshes its token), so they're
/// compared with the reading taken just before the delete.
fn discard_new_remote(backend: &mut impl Backend, id: &str) -> Result<(), String> {
    let unconfirmed =
        "Couldn't confirm that rclone's copy of the unfinished connection was removed.";
    let current = configuration(backend, None).map_err(|error| format!("{unconfirmed} {error}"))?;
    if !current.contains_key(id) {
        return Ok(());
    }
    backend
        .mutate(&["config", "delete", id])
        .map_err(|error| format!("{unconfirmed} {error}"))?;
    let after = configuration(backend, None).map_err(|error| format!("{unconfirmed} {error}"))?;
    if after.contains_key(id) || !other_remotes_unchanged(&current, &after, id) {
        return Err(unconfirmed.into());
    }
    Ok(())
}

/// Passes on a read-only step's result. Nothing has been written when one fails, so the request
/// is reported unchanged and the user can simply try again; a read that only happens after a write
/// must not use this.
pub(super) fn before_write<T>(
    step: Result<T, String>,
    receipt: &impl Fn(Receipt) -> Result<(), String>,
) -> Result<T, String> {
    step.or_else(|error| {
        receipt(Receipt::Unchanged)?;
        Err(error)
    })
}

fn other_remotes_unchanged(before: &Configuration, after: &Configuration, id: &str) -> bool {
    before
        .iter()
        .filter(|(name, _)| name.as_str() != id)
        .eq(after.iter().filter(|(name, _)| name.as_str() != id))
}

#[derive(Deserialize)]
struct Directory {
    #[serde(rename = "Name")]
    _name: String,
    #[serde(rename = "Path")]
    _path: String,
    #[serde(rename = "IsDir")]
    is_dir: bool,
}

fn check_listing(output: &str) -> Result<(), String> {
    let rows: Vec<Object<Directory>> = serde_json::from_str(output)
        .map_err(|_| "rclone returned an invalid directory listing.".to_owned())?;
    if rows.iter().all(|Object(row)| row.is_dir) {
        Ok(())
    } else {
        Err("rclone returned a non-directory in a directories-only listing.".into())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inspection {
    pub saved_fields_match: bool,
    pub previous_fields_match: bool,
    pub remote_absent: bool,
}

impl Inspection {
    pub fn confirms(&self, receipt: Receipt) -> bool {
        match receipt {
            Receipt::Saved => self.saved_fields_match,
            Receipt::Deleted => self.remote_absent,
            Receipt::Unchanged => true,
            Receipt::Unconfirmed => false,
        }
    }
}

pub(super) fn inspect(
    backend: &mut impl Backend,
    change: &Change,
    cancel: &AtomicBool,
) -> Result<Inspection, String> {
    let current = configuration(backend, Some(cancel))?;
    let conn = change.connection();
    if !current.contains_key(&conn.id) {
        return Ok(Inspection {
            previous_fields_match: change.previous().is_none(),
            remote_absent: true,
            ..Inspection::default()
        });
    }
    let options = options(backend, conn.kind, Some(cancel))?;
    let matches = |conn: &Conn| -> Result<bool, String> {
        match current.get(&conn.id) {
            Some(remote)
                if remote.get("type").map(String::as_str) == Some(conn.kind.rclone_type()) =>
            {
                matches_values(remote, &pairs(conn, &conn.values, true)?, &options)
            }
            _ => Ok(false),
        }
    };
    Ok(Inspection {
        saved_fields_match: matches(conn)?,
        previous_fields_match: match change.previous() {
            Some(previous) => matches(previous)?,
            None => !current.contains_key(&conn.id),
        },
        remote_absent: !current.contains_key(&conn.id),
    })
}

pub(super) struct Save<'a> {
    pub connection: &'a Conn,
    pub previous: Option<&'a Conn>,
    pub secrets: &'a BTreeMap<String, String>,
    pub sign_in: bool,
    pub cancel: &'a AtomicBool,
}

pub(super) fn confirm_connection(
    backend: &mut impl Backend,
    conn: &Conn,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let before = configuration(backend, Some(cancel))?;
    let options = options(backend, conn.kind, Some(cancel))?;
    expected_remote(&before, conn, &options)?;
    Ok(())
}

pub(super) fn save(
    backend: &mut impl Backend,
    request: Save<'_>,
    progress: &impl Fn(&str),
    receipt: &impl Fn(Receipt) -> Result<(), String>,
) -> Result<(), String> {
    let Save {
        connection: conn,
        previous,
        secrets,
        sign_in,
        cancel,
    } = request;
    if secrets.keys().any(|key| {
        !conn
            .kind
            .fields()
            .iter()
            .any(|field| field.key == key && field.kind == FieldKind::Secret)
    }) || conn
        .values
        .values()
        .chain(secrets.values())
        .any(|value| value.contains(['\0', '\r', '\n']))
        || conn.root.contains('\0')
    {
        receipt(Receipt::Unchanged)?;
        return Err("The connection contains an unsupported field or a null/newline value. No remote was changed.".into());
    }
    let before = before_write(configuration(backend, None), receipt)?;
    let options = before_write(options(backend, conn.kind, None), receipt)?;
    if let Some(previous) = previous {
        expected_remote(&before, previous, &options)?;
    } else if before.contains_key(&conn.id) {
        receipt(Receipt::Unchanged)?;
        return Err("That backend remote ID already exists. It was not replaced; choose a fresh connection ID.".into());
    }
    // Signing in and preparing passwords only read: nothing is written before `config create` or
    // `update`, so any failure here, including a browser sign-in cancelled by the user, leaves
    // the backend unchanged and must say so, or the request would stay unresolved.
    let prepared = (|| {
        let mut all = conn.values.clone();
        all.extend(
            secrets
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        let mut expected = pairs(conn, &all, previous.is_some())?;
        if conn.kind.oauth() && (previous.is_none() || sign_in) {
            progress("Finish signing in in your browser, then return here.");
            let mut args = vec!["authorize", conn.kind.rclone_type()];
            if std::env::var_os("LUCIS_ROVER_NO_BROWSER").is_some() {
                args.push("--auth-no-open-browser");
            }
            let output = backend.read(&args, 600, Some(cancel))?;
            let token = parse_token(&output).ok_or("Signing in did not return a token.")?;
            let token_json: serde_json::Value = serde_json::from_str(&token)
                .map_err(|_| "Signing in returned an invalid token.")?;
            if token_json
                .get("access_token")
                .and_then(serde_json::Value::as_str)
                .is_none_or(str::is_empty)
            {
                return Err("Signing in did not return a usable access token.".into());
            }
            expected.insert("token".into(), token);
        }
        for (key, value) in &mut expected {
            let option = options
                .get(key)
                .ok_or("rclone did not describe a required configuration option.")?;
            if option.is_password && !value.is_empty() {
                let output = backend.read(&["obscure", value], 30, None)?;
                let obscured = output.trim();
                let expected_len = value
                    .len()
                    .checked_add(16)
                    .and_then(|length| length.checked_mul(4))
                    .and_then(|length| length.checked_add(2))
                    .map(|length| length / 3)
                    .ok_or("The password is too large to obscure safely.")?;
                if obscured.len() != expected_len
                    || !obscured
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                {
                    return Err(
                        "rclone did not return a valid obscured password. No remote was changed."
                            .into(),
                    );
                }
                *value = obscured.to_owned();
            }
        }
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Configuration was cancelled before the remote write. Browser sign-in may have completed independently.".to_owned());
        }
        Ok(expected)
    })();
    let expected = match prepared {
        Ok(expected) => expected,
        Err(error) => {
            receipt(Receipt::Unchanged)?;
            return Err(error);
        }
    };
    progress("Saving and verifying the backend configuration...");
    let mut args = vec![
        "config".to_owned(),
        if previous.is_some() {
            "update"
        } else {
            "create"
        }
        .into(),
        conn.id.clone(),
    ];
    if previous.is_none() {
        args.push(conn.kind.rclone_type().into());
    }
    args.extend(expected.iter().map(|(key, value)| format!("{key}={value}")));
    args.push("--no-obscure".into());
    let mut warnings = Vec::new();
    let written = protocol::configure(args, &conn.id, |args| {
        let reply = backend.mutate(args)?;
        warnings.extend(reply.warning);
        Ok(reply.stdout)
    })
    .map_err(|error| {
        if warnings.is_empty() {
            error
        } else {
            format!("{error}\nBackend diagnostics: {}", warnings.join("\n"))
        }
    });
    if let Err(error) = written {
        // rclone's own `config create` failed. The ID was absent before, so anything saved under
        // it came from this request: remove it, and the failed attempt leaves nothing to resolve.
        // An edit's earlier settings, and a create that finished but reads back differently
        // (rclone may refresh a token while it works), are never deleted.
        if previous.is_some() {
            return Err(error);
        }
        return match discard_new_remote(backend, &conn.id) {
            Ok(()) => {
                receipt(Receipt::Unchanged)?;
                Err(format!(
                    "Adding the connection didn't work, and nothing was kept, so it's safe to try again.\n\n{error}"
                ))
            }
            Err(cleanup) => Err(format!("{error}\n{cleanup}")),
        };
    }
    {
        let after = configuration(backend, None)?;
        let saved = after.get(&conn.id)
            .filter(|remote| remote.get("type").map(String::as_str) == Some(conn.kind.rclone_type()))
            .ok_or("rclone finished, but fresh readback did not confirm the requested remote. Configuration is unconfirmed.")?;
        if !matches_values(saved, &expected, &options)?
            || !other_remotes_unchanged(&before, &after, &conn.id)
            || before.get(&conn.id).is_some_and(|previous| {
                previous.iter().any(|(key, value)| {
                    key != "type" && !expected.contains_key(key) && saved.get(key) != Some(value)
                })
            })
        {
            return Err("Fresh backend readback did not match the requested change or preserve existing configuration. The result is unconfirmed; no rollback was attempted.".into());
        }
    }
    receipt(Receipt::Saved)?;
    progress("Checking the connection...");
    let check = backend
        .read(
            &[
                "lsjson",
                "--max-depth",
                "1",
                "--dirs-only",
                "--contimeout",
                "15s",
                "--timeout",
                "20s",
                "--retries",
                "1",
                "--low-level-retries",
                "1",
                &conn.remote(),
            ],
            60,
            Some(cancel),
        )
        .and_then(|output| check_listing(&output));
    if let Err(error) = check {
        warnings.push(format!("Connection verification failed: {error}"));
    }
    if warnings.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "The configuration was saved, but needs attention: {}. It was kept; no rollback or automatic reconnect was attempted.",
            warnings.join("\n")
        ))
    }
}

pub(super) fn remove(
    backend: &mut impl Backend,
    conn: &Conn,
    receipt: &impl Fn(Receipt) -> Result<(), String>,
) -> Result<(), String> {
    let before = before_write(configuration(backend, None), receipt)?;
    if !before.contains_key(&conn.id) {
        receipt(Receipt::Deleted)?;
        return Ok(());
    }
    let options = before_write(options(backend, conn.kind, None), receipt)?;
    expected_remote(&before, conn, &options)?;
    let reply = backend.mutate(&["config", "delete", &conn.id])?;
    let after = configuration(backend, None)?;
    if after.contains_key(&conn.id) || !other_remotes_unchanged(&before, &after, &conn.id) {
        return Err("rclone finished, but deletion readback was not confirmed or other remotes changed. Saved metadata was kept; do not retry automatically.".into());
    }
    receipt(Receipt::Deleted)?;
    match reply.warning {
        Some(warning) => Err(format!(
            "Deletion was confirmed, but rclone reported diagnostics: {warning}. Review the retained receipt before resolving metadata."
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
