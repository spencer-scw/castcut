//! Single-line text input buffer with a movable cursor.
//!
//! Used by the `:` command palette, `/` search, the chapter marker prompt,
//! and the metadata modal's per-row editors. Tracks the cursor in *bytes* but
//! exposes char counts for screen positioning. Inserts/deletes always land on
//! UTF-8 char boundaries.

#[derive(Debug, Clone, Default)]
pub struct LineEditor {
    buf: String,
    /// Byte offset of the cursor. Always at a char boundary.
    cursor: usize,
}

impl LineEditor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from(s: impl Into<String>) -> Self {
        let buf = s.into();
        let cursor = buf.len();
        Self { buf, cursor }
    }

    pub fn as_str(&self) -> &str {
        &self.buf
    }

    /// Char count of the prefix up to the cursor. This is what the renderer
    /// uses to place the terminal cursor — bytes don't map 1:1 to columns
    /// (multi-byte runes count once).
    pub fn cursor_col(&self) -> usize {
        self.buf[..self.cursor].chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn set(&mut self, s: impl Into<String>) {
        self.buf = s.into();
        self.cursor = self.buf.len();
    }

    pub fn clear(&mut self) {
        self.buf.clear();
        self.cursor = 0;
    }

    /// Drain the buffer, leaving the editor empty. The caller usually wants
    /// to consume the typed text on Enter without an extra allocation.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.buf)
    }

    pub fn insert(&mut self, c: char) {
        self.buf.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    /// Delete the char immediately before the cursor.
    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = prev_char_boundary(&self.buf, self.cursor);
        self.buf.replace_range(prev..self.cursor, "");
        self.cursor = prev;
    }

    /// Delete the char at the cursor (forward-delete / Delete key).
    pub fn delete(&mut self) {
        if self.cursor >= self.buf.len() {
            return;
        }
        let next = next_char_boundary(&self.buf, self.cursor);
        self.buf.replace_range(self.cursor..next, "");
    }

    pub fn left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.cursor = prev_char_boundary(&self.buf, self.cursor);
    }

    pub fn right(&mut self) {
        if self.cursor >= self.buf.len() {
            return;
        }
        self.cursor = next_char_boundary(&self.buf, self.cursor);
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.buf.len();
    }

    /// Kill from the cursor back through one whitespace-delimited word
    /// (readline `unix-word-rubout` semantics: skip trailing whitespace,
    /// then a run of non-whitespace).
    pub fn kill_word_back(&mut self) {
        let start = self.cursor;
        let mut i = self.cursor;
        // Skip whitespace immediately before the cursor.
        while i > 0 {
            let p = prev_char_boundary(&self.buf, i);
            let c = self.buf[p..i].chars().next().unwrap_or(' ');
            if !c.is_whitespace() {
                break;
            }
            i = p;
        }
        // Skip the word itself.
        while i > 0 {
            let p = prev_char_boundary(&self.buf, i);
            let c = self.buf[p..i].chars().next().unwrap_or(' ');
            if c.is_whitespace() {
                break;
            }
            i = p;
        }
        self.buf.replace_range(i..start, "");
        self.cursor = i;
    }

    /// Truncate the buffer at the cursor (Ctrl-K).
    pub fn kill_to_end(&mut self) {
        self.buf.truncate(self.cursor);
    }

    /// Delete from the start of the buffer up to the cursor (Ctrl-U).
    pub fn kill_to_home(&mut self) {
        self.buf.replace_range(0..self.cursor, "");
        self.cursor = 0;
    }
}

fn prev_char_boundary(s: &str, mut i: usize) -> usize {
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, mut i: usize) -> usize {
    let len = s.len();
    if i >= len {
        return len;
    }
    i += 1;
    while i < len && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_at_cursor_advances() {
        let mut e = LineEditor::new();
        e.insert('a');
        e.insert('b');
        e.insert('c');
        assert_eq!(e.as_str(), "abc");
        assert_eq!(e.cursor_col(), 3);
    }

    #[test]
    fn left_right_navigate_chars() {
        let mut e = LineEditor::from("abc");
        e.left();
        e.left();
        assert_eq!(e.cursor_col(), 1);
        e.insert('Z');
        assert_eq!(e.as_str(), "aZbc");
        assert_eq!(e.cursor_col(), 2);
        e.right();
        e.right();
        assert_eq!(e.cursor_col(), 4);
        e.right(); // past end is a no-op
        assert_eq!(e.cursor_col(), 4);
    }

    #[test]
    fn home_end_and_kills() {
        let mut e = LineEditor::from("hello world");
        e.home();
        assert_eq!(e.cursor_col(), 0);
        e.end();
        assert_eq!(e.cursor_col(), 11);
        e.kill_word_back();
        assert_eq!(e.as_str(), "hello ");
        e.kill_word_back();
        assert_eq!(e.as_str(), "");
    }

    #[test]
    fn backspace_and_delete() {
        let mut e = LineEditor::from("abc");
        e.left();
        e.backspace(); // removes 'b'
        assert_eq!(e.as_str(), "ac");
        assert_eq!(e.cursor_col(), 1);
        e.delete(); // removes 'c'
        assert_eq!(e.as_str(), "a");
        assert_eq!(e.cursor_col(), 1);
        e.delete(); // past end no-op
        assert_eq!(e.as_str(), "a");
    }

    #[test]
    fn kill_to_end_and_home() {
        let mut e = LineEditor::from("hello world");
        e.home();
        e.right(); // after 'h'
        e.right(); // after 'e'
        e.kill_to_home();
        assert_eq!(e.as_str(), "llo world");
        assert_eq!(e.cursor_col(), 0);
        e.end();
        e.left();
        e.left();
        e.kill_to_end();
        assert_eq!(e.as_str(), "llo wor");
    }

    #[test]
    fn multibyte_cursor_moves_by_char() {
        // é is 2 bytes in UTF-8, ☃ is 3 bytes. Cursor should still move one
        // visual column per left/right.
        let mut e = LineEditor::from("aé☃b");
        e.home();
        e.right();
        e.right(); // past 'é' (2 bytes)
        assert_eq!(e.cursor_col(), 2);
        e.insert('!');
        assert_eq!(e.as_str(), "aé!☃b");
    }
}
