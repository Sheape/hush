//! Cutting a command's output into text, up to the mark that says it is over.

/// Memory use is bounded by the size of what is pushed at once.
pub(super) struct Chunks {
    /// Follows the output; then come the exit code and a newline.
    mark: Vec<u8>,
    /// The start of a character or of the mark, if more follows.
    held: Vec<u8>,
}

impl Chunks {
    pub fn new(mark: Vec<u8>) -> Self {
        Self { mark, held: vec![] }
    }

    pub fn push(&mut self, bytes: &[u8]) -> (String, Option<i32>) {
        self.held.extend_from_slice(bytes);
        let found = self
            .held
            .windows(self.mark.len())
            .position(|w| w == self.mark);
        if let Some(at) = found {
            let code = &self.held[at + self.mark.len()..];
            let code = code.strip_suffix(b"\n").map(String::from_utf8_lossy);
            let code = code.map(|c| c.parse().unwrap_or(-1));
            let text = String::from_utf8_lossy(&self.held[..at]).into();
            self.held.drain(..at);
            return (text, code);
        }
        let marks = |end: &usize| self.mark.starts_with(&self.held[*end..]);
        let first = self.held.len().saturating_sub(self.mark.len());
        let end = (first..self.held.len()).find(marks);
        let end = end.unwrap_or(self.held.len());
        let end = end - unfinished(&self.held[..end]);
        let text = String::from_utf8_lossy(&self.held[..end]).into();
        self.held.drain(..end);
        (text, None)
    }

    /// What was held back, once no more can come.
    pub fn rest(self) -> String {
        String::from_utf8_lossy(&self.held).into()
    }
}

/// Bytes at the end that begin a character without completing it.
fn unfinished(bytes: &[u8]) -> usize {
    let tail = bytes.len().saturating_sub(3);
    let start = (tail..bytes.len()).rfind(|i| bytes[*i] & 0xC0 != 0x80);
    let cut = |i: &usize| {
        let error = std::str::from_utf8(&bytes[*i..]).err();
        error.is_some_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
    };
    start.filter(cut).map_or(0, |i| bytes.len() - i)
}
