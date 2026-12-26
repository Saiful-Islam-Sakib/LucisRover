//! Plain-language explanations for cloud errors. rclone and the cloud services report problems
//! in their own terms; a known one gets a first line that says what happened and what to do,
//! and the original text stays below it, shown as details. The advice assumes nothing was kept,
//! so callers use it only for a change known to have left nothing behind.

/// Known failures, matched case-insensitively, most specific first.
const ADVICE: &[(&[&str], &str)] = &[
    (
        &[
            "failed to query root for drive",
            "you do not have access to create this personal site",
        ],
        "Microsoft wouldn't open this account's OneDrive. Check that the account can use OneDrive at onedrive.live.com, then try again.",
    ),
    (
        &[
            "access_denied",
            "admin approval",
            "need admin",
            "consent_required",
        ],
        "The account didn't allow access. Sign in again and choose Accept; a work or school account may need its administrator to approve rclone.",
    ),
    (
        &[
            "invalid_grant",
            "token expired",
            "couldn't fetch token",
            "unauthenticated",
            "401 unauthorized",
        ],
        "The sign-in has expired or was withdrawn. Choose Edit… and then Sign in again.",
    ),
    (
        &["was cancelled before"],
        "Cancelled. Nothing was saved; try again when you're ready.",
    ),
    (
        &[
            "rate limit",
            "ratelimitexceeded",
            "429 too many requests",
            "too many requests",
        ],
        "The service is limiting requests right now. Wait a few minutes and try again.",
    ),
    (
        &[
            "no such host",
            "dial tcp",
            "connection refused",
            "network is unreachable",
            "i/o timeout",
            "tls handshake timeout",
        ],
        "Couldn't reach the service. Check the internet connection and try again.",
    ),
];

/// Like [`explain`], for the result of adding, editing or removing a connection: one that was
/// only cancelled (the browser sign-in, for example) saved nothing.
pub(crate) fn explain_change(error: &str) -> String {
    if error.trim() == "Cancelled." {
        "Cancelled. Nothing was saved; try again when you're ready.".into()
    } else {
        explain(error)
    }
}

/// Puts a plain explanation in front of a known cloud error; other text is returned as it is.
pub(crate) fn explain(error: &str) -> String {
    let lower = error.to_lowercase();
    ADVICE
        .iter()
        .find(|(patterns, _)| patterns.iter().any(|pattern| lower.contains(pattern)))
        .map_or_else(
            || error.to_owned(),
            |(_, advice)| format!("{advice}\n\n{error}"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_onedrive_says_what_to_do_and_keeps_the_original_error() {
        let raw = r#"Failed to query root for drive "b!x": HTTP error 400 (400 Bad Request) returned body: "{\"error\":{\"code\":\"invalidRequest\",\"message\":\"ObjectHandle is Invalid\"}}""#;
        let explained = explain(raw);
        let message = crate::ui::message::parse(&explained);
        assert!(
            message
                .summary
                .starts_with("Microsoft wouldn't open this account's OneDrive.")
        );
        assert!(message.details.unwrap().ends_with(raw));
    }

    #[test]
    fn other_drive_failures_cancels_and_expired_sign_ins_get_their_own_advice() {
        assert!(
            explain(r#"Failed to query root for drive "b!x": HTTP error 403"#)
                .starts_with("Microsoft wouldn't open")
        );
        assert!(
            explain("Configuration was cancelled before the remote write.")
                .starts_with("Cancelled.")
        );
        assert!(
            explain("oauth2: cannot fetch token: invalid_grant")
                .starts_with("The sign-in has expired")
        );
    }

    #[test]
    fn a_change_cancelled_during_sign_in_says_nothing_was_saved() {
        assert_eq!(
            explain_change("Cancelled."),
            "Cancelled. Nothing was saved; try again when you're ready."
        );
        assert_eq!(explain("Cancelled."), "Cancelled.");
    }

    #[test]
    fn unknown_errors_are_left_as_they_are() {
        let raw = "That backend remote ID already exists. It was not replaced; choose a fresh connection ID.";
        assert_eq!(explain(raw), raw);
    }
}
