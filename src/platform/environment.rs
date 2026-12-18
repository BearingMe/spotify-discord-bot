/// Check whether a command-line argument is present.
pub(crate) fn has_argument(value: &str) -> bool {
    std::env::args().any(|argument| argument == value)
}
