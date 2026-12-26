//! Text being typed, with its caret and its selection. Positions are in bytes.

#[derive(Default, Clone, Debug)]
pub struct Field {
    pub text: String,
    pub caret: usize,
    /// Other end of the selection.
    pub anchor: usize,
    /// What is hidden on the left when the text is too long.
    pub scroll: f32,
    /// The text before the last change, with its caret.
    before: Option<(String, usize)>,
}

impl Field {
    /// A field with this text, all of it selected.
    pub fn new(text: &str) -> Self {
        Field { text: text.into(), caret: text.len(), ..Default::default() }
    }
    pub fn range(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }
    pub fn selected(&self) -> &str {
        let (a, b) = self.range();
        &self.text[a..b]
    }
    pub fn select_all(&mut self) {
        (self.anchor, self.caret) = (0, self.text.len());
    }
    pub fn insert(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        let (a, b) = self.range();
        if a != b || !s.is_empty() {
            self.before = Some((self.text.clone(), self.caret));
        }
        self.text.replace_range(a..b, &s);
        self.caret = a + s.len();
        self.anchor = self.caret;
    }
    /// Goes back to the text before the last change, and forth. Returns whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some((text, caret)) = self.before.take() else { return false };
        self.before = Some((std::mem::replace(&mut self.text, text), self.caret));
        (self.caret, self.anchor) = (caret, caret);
        true
    }
    /// Next place of the caret, one letter or one word away.
    fn next(&self, forward: bool, word: bool) -> usize {
        if word {
            let (a, b) = word_beside(&self.text, self.caret, forward);
            return if forward { b } else { a };
        }
        if forward {
            self.caret + self.text[self.caret..].chars().next().map_or(0, char::len_utf8)
        } else {
            self.caret - self.text[..self.caret].chars().next_back().map_or(0, char::len_utf8)
        }
    }
    pub fn go(&mut self, to: usize, select: bool) {
        self.caret = to;
        if !select {
            self.anchor = to;
        }
    }
    pub fn step(&mut self, forward: bool, word: bool, select: bool) {
        let (a, b) = self.range();
        // The first arrow leaves the selection by its side.
        let to = if a != b && !select && !word { if forward { b } else { a } } else { self.next(forward, word) };
        self.go(to, select);
    }
    pub fn delete(&mut self, forward: bool, word: bool) {
        if self.caret == self.anchor {
            self.anchor = self.next(forward, word);
        }
        self.insert("");
    }
    /// The word under a double click.
    pub fn select_word(&mut self, at: usize) {
        self.anchor = self.text[..at]
            .rfind(|c| !is_letter(c))
            .map_or(0, |i| i + self.text[i..].chars().next().map_or(0, char::len_utf8));
        self.caret = self.text[at..].find(|c| !is_letter(c)).map_or(self.text.len(), |i| at + i);
    }
}
fn is_letter(c: char) -> bool {
    // An emoji counts as a word.
    c.is_alphanumeric() || c == '_' || c as u32 > 0xffff
}
/// The word before or after this place, with the spaces and the signs that come after it.
fn word_beside(text: &str, at: usize, after: bool) -> (usize, usize) {
    if after {
        let word = text[at..].find(|c| !is_letter(c)).map_or(text.len(), |i| at + i);
        (at, text[word..].find(is_letter).map_or(text.len(), |i| word + i))
    } else {
        let word = text[..at].trim_end_matches(|c| !is_letter(c));
        (word.trim_end_matches(is_letter).len(), at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field(text: &str) -> Field {
        Field { text: text.into(), caret: text.len(), ..Default::default() }
    }
    #[test]
    fn typing_replaces_the_selection() {
        let mut f = field("https://a.fr/");
        f.insert("été\n");
        assert_eq!((f.text.as_str(), f.caret), ("été", 5));
        f.delete(false, false);
        f.step(false, false, false);
        f.delete(true, false);
        assert_eq!(f.text, "é");
        assert!(f.undo() && f.text == "ét" && f.undo() && f.text == "é");
    }
    #[test]
    fn finds_the_word_to_delete() {
        let cut = |text: &str, at: usize, after| {
            let (a, b) = word_beside(text, at, after);
            [&text[..a], &text[b..]].concat()
        };
        assert_eq!(cut("zazaze", 6, false), "");
        assert_eq!(cut("one two ", 8, false), "one ");
        assert_eq!(cut("example.com/été", 17, false), "example.com/");
        assert_eq!(cut("one two", 0, true), "two");
        assert_eq!(cut("one two", 7, true), "one two");
        assert_eq!(cut("", 0, false), "");
        assert_eq!(cut("a 😀", 6, false), "a ");
        let mut f = field("one two");
        f.select_word(5);
        assert_eq!(f.selected(), "two");
    }
}
