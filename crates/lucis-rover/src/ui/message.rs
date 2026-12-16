//! Turns raw failure text (command output, OS errors, caught panics) into a short readable
//! summary while keeping the original text available as details.

const SUMMARY_LIMIT: usize = 180;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Message {
    pub summary: String,
    /// The original text, when the summary leaves something out.
    pub details: Option<String>,
}

pub(crate) fn parse(text: &str) -> Message {
    let original = text.trim();
    let summary = if let Some(task) = panicked_task(original) {
        format!(
            "An internal error stopped {task}. Try again; if it keeps happening, report it with the details."
        )
    } else {
        let mut lines = original
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !is_trace(line));
        lines
            .next()
            .map(|first| match first.strip_suffix(':') {
                // "Some items failed:" reads as unfinished; name the first item.
                Some(lead) => match lines.next() {
                    Some(item) => {
                        format!("{lead}: {}", item.trim_start_matches(['-', '•', '*', ' ']))
                    }
                    None => lead.to_owned(),
                },
                None => first.to_owned(),
            })
            .map(|line| clean(&line))
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| {
                if original.is_empty() {
                    "Something went wrong.".to_owned()
                } else {
                    "Something went wrong. See the details.".to_owned()
                }
            })
    };
    let summary = shorten(&summary);
    let details = (summary != original && !original.is_empty()).then(|| original.to_owned());
    Message { summary, details }
}

fn panicked_task(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    let rest = first.strip_prefix("Background task '")?;
    let (name, tail) = rest.split_once('\'')?;
    tail.trim_start()
        .starts_with("panicked")
        .then(|| format!("the {} task", name.replace(['-', '_'], " ")))
}

/// Stack frames and tool diagnostics that never help as a headline.
fn is_trace(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const PREFIXES: [&str; 13] = [
        "at line:",
        "at char:",
        "+ categoryinfo",
        "+ fullyqualifiederrorid",
        "+ ",
        "~",
        "stack backtrace",
        "note: run with `rust_backtrace",
        "traceback (most recent call last)",
        "--- end of",
        "exception stack trace",
        "caused by:",
        "location:",
    ];
    if PREFIXES.iter().any(|prefix| lower.starts_with(prefix)) {
        return true;
    }
    // .NET/Java frames: `at System.IO.File.Open(...)`, but not prose such as "at least".
    if let Some(frame) = line.strip_prefix("at ")
        && frame.split_whitespace().next().is_some_and(|symbol| {
            symbol.contains('.') || symbol.contains("::") || symbol.contains('<')
        })
    {
        return true;
    }
    if lower.starts_with("file \"") && lower.contains("\", line ") {
        return true;
    }
    if lower.starts_with("thread '") && lower.contains("panicked at") {
        return true;
    }
    // Numbered backtrace frames: `12: core::panicking::panic`.
    let digits = lower.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && lower[digits..].starts_with(':') && lower.contains("::")
}

fn clean(line: &str) -> String {
    let mut text = line.to_owned();
    for prefix in ["error: ", "Error: ", "ERROR: ", "fatal: ", "Fatal: "] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.to_owned();
            break;
        }
    }
    while let Some(start) = text.find(" (os error ") {
        let Some(len) = text[start..].find(')') else {
            break;
        };
        text.replace_range(start..start + len + 1, "");
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

fn shorten(text: &str) -> String {
    if text.chars().count() <= SUMMARY_LIMIT {
        return text.to_owned();
    }
    let cut: String = text.chars().take(SUMMARY_LIMIT).collect();
    let cut = match cut.rfind(' ') {
        Some(space) if space > SUMMARY_LIMIT / 2 => &cut[..space],
        _ => &cut,
    };
    format!("{}…", cut.trim_end_matches([' ', ',', ':', ';', '.']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_messages_are_kept_without_details() {
        let message = parse("Couldn't open the folder.");
        assert_eq!(message.summary, "Couldn't open the folder.");
        assert_eq!(message.details, None);
    }

    #[test]
    fn powershell_and_rust_traces_move_to_details() {
        let raw = "Get-Disk : Access denied\nAt line:1 char:1\n+ Get-Disk\n+ ~~~~~~~~\n    + CategoryInfo          : PermissionDenied\n    + FullyQualifiedErrorId : x";
        let message = parse(raw);
        assert_eq!(message.summary, "Get-Disk : Access denied");
        assert_eq!(message.details.as_deref(), Some(raw));

        let dotnet = "Exception calling \"Open\"\n   at System.IO.File.Open(String path)\n   at Program.Main()";
        assert_eq!(parse(dotnet).summary, "Exception calling \"Open\"");
        assert_eq!(
            parse("at least one file is locked").summary,
            "At least one file is locked"
        );

        let panic = "thread 'main' panicked at src\\main.rs:4:5:\nindex out of bounds\nstack backtrace:\n   0: std::panicking::begin_panic\n   1: lucis::main";
        assert_eq!(parse(panic).summary, "Index out of bounds");
    }

    #[test]
    fn os_error_codes_and_prefixes_are_removed_from_the_summary() {
        let message = parse("error: Access is denied. (os error 5)");
        assert_eq!(message.summary, "Access is denied.");
        assert!(message.details.is_some());
    }

    #[test]
    fn caught_panics_get_a_plain_summary() {
        let message = parse("Background task 'folder-size' panicked: attempt to divide by zero");
        assert!(
            message
                .summary
                .starts_with("An internal error stopped the folder size task.")
        );
        assert!(message.details.unwrap().contains("divide by zero"));
    }

    #[test]
    fn long_lines_are_shortened_on_a_word_boundary() {
        let message = parse(&"word ".repeat(100));
        assert!(message.summary.ends_with('…'));
        assert!(message.summary.chars().count() <= SUMMARY_LIMIT + 1);
        assert!(message.details.is_some());
    }

    #[test]
    fn a_heading_line_names_its_first_item_instead_of_ending_with_a_colon() {
        let message = parse(
            "Some locations couldn't be inspected:\n- D:\\: Access is denied. (os error 5)\nE:\\: busy",
        );
        assert_eq!(
            message.summary,
            "Some locations couldn't be inspected: D:\\: Access is denied."
        );
        assert!(message.details.unwrap().contains("E:\\: busy"));
        assert_eq!(parse("Nothing follows:").summary, "Nothing follows");
    }

    #[test]
    fn trace_only_text_still_has_a_summary() {
        assert_eq!(
            parse("At line:1 char:1\n+ x").summary,
            "Something went wrong. See the details."
        );
        assert_eq!(parse("").summary, "Something went wrong.");
    }
}
