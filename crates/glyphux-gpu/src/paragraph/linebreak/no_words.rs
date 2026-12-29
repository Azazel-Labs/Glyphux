//! What stands in for `words` without the feature: no script's words are known, so text without spaces stays on its line.

#[derive(Clone, Default)]
pub(super) struct Words {}

impl Words {
    #[allow(clippy::unused_self)] // As the one with the feature is called.
    pub(super) fn start(&mut self, _at: usize, _rest: &str, _before: &str) -> bool {
        false
    }
}

pub(super) fn is_letter(_c: char) -> bool {
    false
}
