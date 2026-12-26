//! How well a line of the palette fits what was typed.
//!
//! Every word of the query must be found somewhere in the line. How it is found counts:
//! a whole word before the start of one, initials (`nt` for New thread), the middle of
//! a word, and last letters that are merely in order. A find in the title counts more
//! than one in the text beside it.

use std::ops::Range;

/// Text made ready to be searched many times. Every letter is one lower-case `char`, so
/// that places in it are also places in the original.
#[derive(Debug, Clone)]
pub struct Text {
    letters: Vec<char>,
    /// Whether a word begins at each letter.
    begins: Vec<bool>,
}

impl Text {
    pub fn new(text: &str) -> Self {
        let mut before = ' ';
        let begins = text.chars().map(|c| {
            let begins = c.is_alphanumeric()
                && (!before.is_alphanumeric() || (c.is_uppercase() && before.is_lowercase()));
            before = c;
            begins
        });
        Self {
            begins: begins.collect(),
            letters: text.chars().map(small).collect(),
        }
    }

    fn ends_at(&self, at: usize) -> bool {
        self.letters.get(at).is_none_or(|c| !c.is_alphanumeric())
    }
}

fn small(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The words of what was typed.
pub fn words(query: &str) -> Vec<Vec<char>> {
    let words = query.split_whitespace();
    words
        .map(|word| word.chars().map(small).collect())
        .collect()
}

/// A line that fits.
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    /// More is better.
    pub points: f32,
    /// Which letters of the title were found, to be shown strong. In order and apart.
    pub marks: Vec<Range<usize>>,
}

const WHOLE_WORD: f32 = 100.;
const WORD_START: f32 = 85.;
const INITIALS: f32 = 65.;
/// For initials of the whole title.
const ALL_INITIALS: f32 = 12.;
const INSIDE: f32 = 45.;
const IN_ORDER: f32 = 20.;
/// For what begins the title.
const FIRST: f32 = 15.;
/// Of a find beside the title.
const BESIDE: f32 = 0.6;
/// Fewer letters than this are in order nearly everywhere.
const IN_ORDER_FROM: usize = 3;

/// `None` if a word is found nowhere. Without words everything fits alike.
pub fn fit(words: &[Vec<char>], title: &Text, beside: &[Text]) -> Option<Fit> {
    let mut points = 0.;
    let mut letters: Vec<usize> = Vec::new();
    for word in words {
        let in_title = find(word, title);
        let best_beside = beside
            .iter()
            .filter_map(|text| find(word, text))
            // Keywords and names are short. Letters in order there mean nothing.
            .filter(|(points, _)| *points > IN_ORDER + FIRST)
            .map(|(points, _)| points * BESIDE)
            .max_by(f32::total_cmp);
        match (in_title, best_beside) {
            (Some((here, found)), there) if there.is_none_or(|there| here >= there) => {
                points += here;
                letters.extend(found);
            }
            (_, Some(there)) => points += there,
            _ => return None,
        }
    }
    let count = words.len().max(1) as f32;
    let typed: usize = words.iter().map(Vec::len).sum();
    // Of two that fit alike the shorter one is meant.
    let share = typed as f32 / title.letters.len().max(typed).max(1) as f32;
    Some(Fit {
        points: points / count + 10. * share,
        marks: joined(letters),
    })
}

/// How well one word fits, and the letters that were found.
fn find(word: &[char], text: &Text) -> Option<(f32, Vec<usize>)> {
    let from = |at: usize| text.letters[at..].starts_with(word);
    let places = 0..text.letters.len();
    let first = |at: usize| if at == 0 { FIRST } else { 0. };
    let mut start = None;
    let mut inside = None;
    for at in places.filter(|at| from(*at)) {
        let end = at + word.len();
        if text.begins[at] && text.ends_at(end) {
            return Some((WHOLE_WORD + first(at), (at..end).collect()));
        }
        match text.begins[at] {
            true => start = start.or(Some(at)),
            false => inside = inside.or(Some(at)),
        }
    }
    if let Some(at) = start {
        return Some((WORD_START + first(at), (at..at + word.len()).collect()));
    }
    if let Some((points, marks)) = initials(word, text) {
        return Some((points, marks));
    }
    if let Some(at) = inside {
        return Some((INSIDE, (at..at + word.len()).collect()));
    }
    in_order(word, text)
}

/// Each letter begins a word, and no word between them is left out.
fn initials(word: &[char], text: &Text) -> Option<(f32, Vec<usize>)> {
    let starts: Vec<usize> = (0..text.letters.len())
        .filter(|at| text.begins[*at])
        .collect();
    if word.len() < 2 {
        return None;
    }
    let run = starts.windows(word.len()).find(|run| {
        let letters = run.iter().map(|at| &text.letters[*at]);
        letters.eq(word)
    })?;
    let first = if run[0] == 0 { FIRST } else { 0. };
    let all = if run.len() == starts.len() {
        ALL_INITIALS
    } else {
        0.
    };
    Some((INITIALS + first + all, run.to_vec()))
}

/// The letters in order, from the start of a word and not strewn too widely.
fn in_order(word: &[char], text: &Text) -> Option<(f32, Vec<usize>)> {
    if word.len() < IN_ORDER_FROM {
        return None;
    }
    let tries = (0..text.letters.len()).filter(|at| text.begins[*at]);
    let found = tries.filter_map(|start| {
        let mut marks = Vec::with_capacity(word.len());
        let mut left = word.iter();
        let mut next = left.next()?;
        let near = text.letters.iter().enumerate().skip(start);
        for (at, letter) in near.take(3 * word.len()) {
            if letter != next {
                if at == start {
                    return None;
                }
                continue;
            }
            marks.push(at);
            match left.next() {
                Some(letter) => next = letter,
                None => return Some((at + 1 - start, marks)),
            }
        }
        None
    });
    let (span, marks) = found.min_by_key(|(span, _)| *span)?;
    Some((IN_ORDER * word.len() as f32 / span as f32, marks))
}

fn joined(mut letters: Vec<usize>) -> Vec<Range<usize>> {
    letters.sort_unstable();
    let mut marks: Vec<Range<usize>> = Vec::new();
    for at in letters {
        match marks.last_mut() {
            Some(last) if at <= last.end => last.end = last.end.max(at + 1),
            _ => marks.push(at..at + 1),
        }
    }
    marks
}

/// The same places as bytes of `text`, which is what drawing wants.
pub fn as_bytes(text: &str, marks: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    starts.push(text.len());
    let marks = marks.iter().filter(|mark| mark.end < starts.len());
    marks.map(|m| starts[m.start]..starts[m.end]).collect()
}
