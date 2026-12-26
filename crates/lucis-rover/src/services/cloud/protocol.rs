use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};

pub(super) fn configure(
    mut args: Vec<String>,
    id: &str,
    mut run: impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<(), String> {
    args.push("--non-interactive".into());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut out = run(&refs)?;
    let mut remaining = 12;
    loop {
        let Step::Question { state, answer } = parse_question(&out)? else {
            return Ok(());
        };
        if remaining == 0 {
            return Err(
                "rclone kept asking questions; configuration completion was not acknowledged."
                    .into(),
            );
        }
        remaining -= 1;
        out = run(&[
            "config",
            "update",
            id,
            "--continue",
            "--state",
            &state,
            "--result",
            &answer,
            "--non-interactive",
        ])?;
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Done,
    Question { state: String, answer: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Reply {
    state: String,
    error: String,
    option: Option<Object<Prompt>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Prompt {
    name: String,
    default_str: String,
    #[serde(default)]
    required: bool,
    examples: Option<Vec<Object<Example>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Example {
    value: String,
    #[serde(default)]
    help: String,
}

// Derived structs alone also accept arrays; rclone's wire format requires objects.
pub(super) struct Object<T>(pub(super) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a configuration object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

fn parse_question(out: &str) -> Result<Step, String> {
    let Object(reply): Object<Reply> = serde_json::from_str(out).map_err(|error| {
        format!(
            "rclone returned invalid configuration JSON at line {}, column {} ({:?}). Configuration completion was not acknowledged.",
            error.line(),
            error.column(),
            error.classify()
        )
    })?;
    if !reply.error.is_empty() {
        return Err(reply.error);
    }
    if reply.state.is_empty() {
        return if reply.option.is_none() {
            Ok(Step::Done)
        } else {
            Err("rclone returned a question without a continuation state. Configuration completion was not acknowledged.".into())
        };
    }
    let prompt = reply
        .option
        .map(|Object(prompt)| prompt)
        .filter(|prompt| !prompt.name.is_empty())
        .ok_or(
            "rclone returned a continuation without a valid question. Configuration completion was not acknowledged.",
        )?;
    // rclone offers a OneDrive account's drives in Microsoft's order, which can start with hidden
    // system drives ("ODCMetadataArchive") that can't be opened; the user's own drive is named
    // OneDrive.
    let own_drive = (prompt.name == "config_driveid")
        .then_some(prompt.examples.as_ref())
        .flatten()
        .and_then(|examples| {
            examples
                .iter()
                .find(|Object(example)| example.help.starts_with("OneDrive ("))
        })
        .map(|Object(example)| example.value.clone());
    let answer = if prompt.name == "config_refresh_token" {
        "false".to_owned()
    } else if let Some(drive) = own_drive {
        drive
    } else if !prompt.default_str.is_empty() {
        prompt.default_str
    } else {
        prompt
            .examples
            .and_then(|examples| examples.into_iter().next())
            .map(|Object(example)| example.value)
            .unwrap_or_default()
    };
    if prompt.required && answer.is_empty() {
        return Err("rclone needs input with no usable default. Configuration completion was not acknowledged; no empty answer was submitted.".into());
    }
    Ok(Step::Question {
        state: reply.state,
        answer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Vec<String> {
        ["config", "create", "mp010203", "drive"]
            .map(str::to_owned)
            .into()
    }

    #[test]
    fn questions_use_existing_defaults_and_do_not_replace_the_refresh_token() {
        let q = parse_question(
            "{\"State\":\"*oauth-confirm,choose_type,,\",\"Option\":{\"Name\":\"config_refresh_token\",\"DefaultStr\":\"true\"},\"Error\":\"\"}",
        )
        .unwrap();
        assert_eq!(
            q,
            Step::Question {
                state: "*oauth-confirm,choose_type,,".into(),
                answer: "false".into(),
            }
        );
        let q = parse_question("{\"State\":\"s\",\"Option\":{\"Name\":\"drive\",\"DefaultStr\":\"\",\"Examples\":[{\"Value\":\"abc\"}]},\"Error\":\"\"}").unwrap();
        assert_eq!(
            q,
            Step::Question {
                state: "s".into(),
                answer: "abc".into(),
            }
        );
    }

    #[test]
    fn a_onedrive_account_uses_its_own_drive_not_the_first_system_drive() {
        let q = parse_question(
            r#"{"State":"s","Option":{"Name":"config_driveid","DefaultStr":"b!meta","Examples":[
            {"Value":"b!meta","Help":"ODCMetadataArchive (personal)"},
            {"Value":"A104","Help":"OneDrive (personal)"},
            {"Value":"A104","Help":"Bundles_b896 (personal)"}]},"Error":""}"#,
        )
        .unwrap();
        assert_eq!(
            q,
            Step::Question {
                state: "s".into(),
                answer: "A104".into(),
            }
        );
        let q = parse_question(
            r#"{"State":"s","Option":{"Name":"config_driveid","DefaultStr":"b!docs","Examples":[
            {"Value":"b!docs","Help":"Documents (business)"}]},"Error":""}"#,
        )
        .unwrap();
        assert!(matches!(q, Step::Question { answer, .. } if answer == "b!docs"));
    }

    #[test]
    fn missing_malformed_or_invalid_replies_are_not_configuration_success() {
        for reply in [
            "",
            "private-input-not-for-diagnostics",
            "{]",
            "null",
            "[]",
            r#"["","",null]"#,
            "{}",
            r#"{"State":null,"Error":""}"#,
            r#"{"State":false,"Error":""}"#,
            r#"{"State":"","Error":null}"#,
            r#"{"State":"next","Error":""}"#,
            r#"{"State":"next","Error":"","Option":["drive","yes",false,null]}"#,
            r#"{"State":"next","Error":"","Option":{"Name":"drive","DefaultStr":"","Examples":[["drive"]]}}"#,
            r#"{"State":"next","Error":"","Option":{"Name":"drive","Name":"other","DefaultStr":"yes"}}"#,
            r#"{"State":"","Error":"","Option":{"Name":"unexpected","DefaultStr":""}}"#,
            r#"{"State":"","State":"next","Error":""}"#,
            r#"{"State":"","Error":""} trailing"#,
            r#"ignored prefix {"State":"","Error":""}"#,
        ] {
            let mut calls = 0;
            let result = configure(args(), "mp010203", |_| {
                calls += 1;
                Ok(reply.into())
            });
            let error = result.expect_err("Invalid output must not acknowledge configuration");
            assert!(!error.contains("private-input-not-for-diagnostics"));
            assert_eq!(calls, 1, "{reply}");
        }
    }

    #[test]
    fn continuation_uses_the_same_remote_and_requires_an_explicit_terminal_reply() {
        let mut replies = [
            r#"{"State":"choose-drive","Error":"","Option":{"Name":"drive","DefaultStr":"","Examples":[{"Value":"owned-drive"}]}}"#,
            r#"{"State":"","Error":"","Option":null,"Result":"","FutureField":true}"#,
        ]
        .into_iter();
        let mut calls = Vec::new();
        configure(args(), "mp010203", |args| {
            calls.push(args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>());
            Ok(replies.next().unwrap().into())
        })
        .unwrap();
        assert_eq!(
            calls,
            [
                vec!["config", "create", "mp010203", "drive", "--non-interactive"],
                vec![
                    "config",
                    "update",
                    "mp010203",
                    "--continue",
                    "--state",
                    "choose-drive",
                    "--result",
                    "owned-drive",
                    "--non-interactive",
                ],
            ]
        );
    }

    #[test]
    fn backend_errors_and_unanswerable_questions_stop_without_more_commands() {
        for (reply, expected) in [
            (
                r#"{"State":"retry","Error":"injected configuration failure","Option":null}"#,
                "injected configuration failure",
            ),
            (
                r#"{"State":"choose","Error":"","Option":{"Name":"drive","DefaultStr":"","Required":true}}"#,
                "needs input",
            ),
            (
                r#"{"State":"choose","Error":"","Option":{"Name":"","DefaultStr":"true"}}"#,
                "valid question",
            ),
            (
                r#"{"State":"choose","Error":"","Option":{"Name":"drive","DefaultStr":null}}"#,
                "invalid configuration JSON",
            ),
        ] {
            let mut calls = 0;
            let error = configure(args(), "mp010203", |_| {
                calls += 1;
                Ok(reply.into())
            })
            .unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn continuation_budget_accepts_the_last_terminal_reply_without_an_extra_mutation() {
        for questions in [12, 13] {
            let mut calls = 0;
            let result = configure(args(), "mp010203", |_| {
                calls += 1;
                Ok(if calls <= questions {
                    r#"{"State":"next","Error":"","Option":{"Name":"drive","DefaultStr":"owned"}}"#
                } else {
                    r#"{"State":"","Error":"","Option":null}"#
                }
                .into())
            });
            assert_eq!(calls, 13);
            if questions == 12 {
                result.unwrap();
            } else {
                assert!(result.unwrap_err().contains("not acknowledged"));
            }
        }
    }
}
