//! Where the words on screen are in the Markdown of the page, and the other way round.

use super::{
    document::Doc,
    inline::{Rich, trace},
};
use std::ops::Range;

pub struct Map {
    pub rich: Rich,
    from: Vec<Range<usize>>,
    marks: Vec<(Range<usize>, Range<usize>)>,
}

impl Map {
    /// `None` for a block without words of its own.
    pub fn new(doc: &Doc, ix: usize) -> Option<Self> {
        let block = &doc.blocks()[ix];
        if !block.kind.has_words() {
            return None;
        }
        let start = doc.place(ix).start;
        let body = block.body();
        let place = |range: &Range<usize>| {
            let end = match range.end.checked_sub(1) {
                Some(last) if !range.is_empty() => body.from[last] + 1,
                _ => body.from[range.start],
            };
            start + body.from[range.start]..start + end
        };
        if !block.kind.is_rich() {
            let from = (0..body.text.len()).map(|at| place(&(at..at + 1)));
            return Some(Self {
                from: from.collect(),
                marks: Vec::new(),
                rich: Rich::plain(body.text),
            });
        }
        let trace = trace(&body.text);
        let marks = trace.marks.iter();
        Some(Self {
            from: trace.from.iter().map(place).collect(),
            marks: marks
                .map(|(words, whole)| (words.clone(), place(whole)))
                .collect(),
            rich: trace.rich,
        })
    }

    /// The Markdown of some words. A mark that begins or ends among them is taken in as a
    /// whole, or its other half would be left behind.
    pub fn source(&self, shown: &str, mut words: Range<usize>) -> Option<Range<usize>> {
        if shown.get(words.clone())?.trim().is_empty() {
            return None;
        }
        if shown != self.rich.text {
            let (before, after) = shown.split_once(&self.rich.text)?;
            if !before.trim().is_empty() || !after.trim().is_empty() {
                return None;
            }
            words = words.start.saturating_sub(before.len())
                ..(words.end - before.len()).min(self.rich.text.len());
        }
        loop {
            let before = words.clone();
            for (mark, _) in &self.marks {
                let apart = mark.end <= words.start || mark.start >= words.end;
                let inside = mark.start <= words.start && mark.end >= words.end;
                if !apart && !inside {
                    words = words.start.min(mark.start)..words.end.max(mark.end);
                }
            }
            if words == before {
                break;
            }
        }
        let mut source = self.from[words.start].start..self.from[words.end - 1].end;
        for (mark, whole) in &self.marks {
            if *mark != words && mark.start >= words.start && mark.end <= words.end {
                source = source.start.min(whole.start)..source.end.max(whole.end);
            }
        }
        Some(source)
    }

    /// The words that some Markdown is about.
    pub fn words(&self, source: &Range<usize>) -> Option<Range<usize>> {
        let inside = |from: &Range<usize>| from.start >= source.start && from.end <= source.end;
        let start = self.from.iter().position(inside)?;
        let end = self.from.iter().rposition(inside)? + 1;
        let text = &self.rich.text;
        (text.is_char_boundary(start) && text.is_char_boundary(end)).then_some(start..end)
    }
}
