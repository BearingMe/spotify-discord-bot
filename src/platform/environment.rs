/// Return an environment variable when it exists and is not blank.
pub(crate) fn non_empty_var(name: &str) -> Option<String> {
    non_empty(std::env::var(name).ok())
}

pub(crate) fn has_argument(value: &str) -> bool {
    std::env::args().any(|argument| argument == value)
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_missing_and_blank_values() {
        assert_eq!(non_empty(None), None);
        assert_eq!(non_empty(Some("  \t".to_owned())), None);
        assert_eq!(
            non_empty(Some(" token ".to_owned())).as_deref(),
            Some(" token ")
        );
    }
}
