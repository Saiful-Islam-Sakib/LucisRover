pub(crate) fn checked_revision(value: &str) -> Option<String> {
    let revision = value.trim();
    if !(7..=64).contains(&revision.len()) || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some(
        revision
            .chars()
            .take(12)
            .collect::<String>()
            .to_ascii_lowercase(),
    )
}

#[cfg(test)]
mod tests {
    use super::checked_revision;

    #[test]
    fn revision_is_validated_and_bounded() {
        assert_eq!(
            checked_revision(" ABCDEF0123456789 "),
            Some("abcdef012345".into())
        );
        assert_eq!(checked_revision("abcdef"), None);
        assert_eq!(checked_revision(&"a".repeat(65)), None);
        assert_eq!(checked_revision("user@host"), None);
    }
}
