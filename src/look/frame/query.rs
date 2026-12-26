use crate::text::begins;

#[derive(Clone, Default)]
pub(in crate::look) struct Query {
    words: Vec<String>,
    loose: bool,
}

impl Query {
    pub(super) fn new(text: &str, loose: bool) -> Query {
        Query {
            words: text.split_whitespace().map(String::from).collect(),
            loose,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub(in crate::look) fn finds(&self, texts: &[&str]) -> bool {
        let has = |text: &str, word: &str| match self.loose {
            true => text.contains(word),
            false => begins(text, word),
        };
        let mut words = self.words.iter();
        words.all(|word| texts.iter().any(|text| has(text, word)))
    }
}
