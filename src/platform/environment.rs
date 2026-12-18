/// Return an environment variable when it exists and is not blank.
pub(crate) fn non_empty_var(name: &str) -> Option<String> {
    non_empty(std::env::var(name).ok())
}

/// Check whether a command-line argument is present.
pub(crate) fn has_argument(value: &str) -> bool {
    std::env::args().any(|argument| argument == value)
}

/// Drop the value if it is missing or only whitespace.
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case::missing(None, None)]
    #[case::empty(Some("".to_owned()), None)]
    #[case::whitespace_only(Some("  \t".to_owned()), None)]
    #[case::nonblank_is_preserved(Some(" token ".to_owned()), Some(" token "))]
    fn filters_missing_and_blank_values(
        #[case] value: Option<String>,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(non_empty(value).as_deref(), expected);
    }
}
