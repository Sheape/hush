use super::{
    document::{Doc, Kind},
    inline::{Mark, Rich, read},
    source_map::Map,
};
use proptest::{collection::vec, prelude::*, sample::Index};

fn source() -> impl Strategy<Value = String> {
    let words = "[a-zé🦀*_`~\\[\\]()!\\\\<>|#+ -]{0,14}";
    let line = prop_oneof![
        4 => ("[ \t]{0,5}(#{1,3} |> ?|- |\\* |- \\[[ x]\\] |[0-9]{1,3}[.)] )?", words)
            .prop_map(|(start, words)| start + &words),
        1 => prop::sample::select(vec![
            "```rust", "```", "~~~", "---", "***", "===", "--", "> [!NOTE]", "<div>", "[a]: b",
            "![alt](hush-media:1)", "| a | b |", "|---|---|", "-", "#", "a\\", "a  ", "\r",
        ]).prop_map(String::from),
        2 => Just(String::new()),
    ];
    vec(line, 0..14).prop_map(|lines| lines.join("\n"))
}

/// Words full of signs that mean something in Markdown.
const SIGNS: &str = "[a-cé🦀*_`~\\[\\]()!\\\\ \n]{0,16}";

fn rich(text: &'static str) -> impl Strategy<Value = Rich> {
    let mark = prop_oneof![
        Just(Mark::Bold),
        Just(Mark::Italic),
        Just(Mark::Strike),
        Just(Mark::Code),
        "[a-z]{1,4}".prop_map(Mark::Link),
    ];
    (text, vec((any::<Index>(), any::<Index>(), mark), 0..4)).prop_map(|(text, marks)| {
        let mut ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        ends.push(text.len());
        let mut rich = Rich::plain(text);
        for (a, b, mark) in marks {
            let (a, b) = (*a.get(&ends), *b.get(&ends));
            rich.marks.push((a.min(b)..a.max(b), mark));
        }
        rich.tidy();
        rich
    })
}

/// What a page is, without names and gaps.
fn shape(doc: &Doc) -> Vec<(Kind, usize, String)> {
    let blocks = doc.blocks().iter();
    blocks
        .map(|b| {
            let text = b.body().text;
            let depth = if text.is_empty() && b.kind == Kind::Text {
                0
            } else {
                b.depth
            };
            (b.kind, depth, text)
        })
        .collect()
}

#[derive(Debug, Clone)]
enum Op {
    Body(Index, String),
    Kind(Index, Kind),
    Insert(Index, Kind, usize, String),
    Remove(Index, Index),
    Move(Index, Index, Index),
    Shift(Index, bool),
    Done(Index, bool),
    Depth(Index, usize),
    Again(Index, Index, Index),
}

fn op() -> impl Strategy<Value = Op> {
    let kind = || {
        prop::sample::select(vec![
            Kind::Text,
            Kind::Heading(2),
            Kind::Bullet,
            Kind::Number,
            Kind::Task(false),
            Kind::Quote,
            Kind::Code,
            Kind::Divider,
        ])
    };
    let words = || "[a-c]{1,3}([ \n]?[a-c#>1.+-]{1,3}){0,3}";
    let ix = any::<Index>;
    prop_oneof![
        (ix(), prop_oneof![words(), Just(String::new())]).prop_map(|(at, s)| Op::Body(at, s)),
        (ix(), kind()).prop_map(|(at, kind)| Op::Kind(at, kind)),
        (ix(), kind(), 0..3usize, words()).prop_map(|(at, k, d, s)| Op::Insert(at, k, d, s)),
        (ix(), ix()).prop_map(|(a, b)| Op::Remove(a, b)),
        (ix(), ix(), ix()).prop_map(|(a, b, to)| Op::Move(a, b, to)),
        (ix(), any::<bool>()).prop_map(|(at, inwards)| Op::Shift(at, inwards)),
        (ix(), any::<bool>()).prop_map(|(at, done)| Op::Done(at, done)),
        (ix(), 0..3usize).prop_map(|(at, depth)| Op::Depth(at, depth)),
        (ix(), ix(), ix()).prop_map(|(a, b, to)| Op::Again(a, b, to)),
    ]
}

fn run(doc: &mut Doc, op: Op) {
    let len = doc.blocks().len();
    let span = |a: Index, b: Index| {
        let (a, b) = (a.index(len), b.index(len));
        a.min(b)..a.max(b) + 1
    };
    match op {
        Op::Body(at, body) => {
            let ix = at.index(len);
            if doc.blocks()[ix].kind.is_rich() || doc.blocks()[ix].kind == Kind::Code {
                doc.set_body(ix, &body);
            }
        }
        Op::Kind(at, kind) => {
            let ix = at.index(len);
            if doc.blocks()[ix].kind.is_rich() {
                let body = doc.blocks()[ix].body().text;
                doc.set_kind(ix, kind, &body);
            }
        }
        Op::Insert(at, kind, depth, body) => {
            doc.insert(at.index(len + 1), kind, depth, &body);
        }
        Op::Remove(a, b) => doc.remove(span(a, b)),
        Op::Move(a, b, to) => {
            doc.relocate(span(a, b), to.index(len + 1));
        }
        Op::Shift(at, inwards) => {
            let ix = at.index(len);
            doc.shift(ix..ix + 1, inwards);
        }
        Op::Done(at, done) => doc.set_done(at.index(len), done),
        Op::Depth(at, depth) => {
            let ix = at.index(len);
            doc.set_depth(ix..doc.family(ix).end, depth);
        }
        Op::Again(a, b, to) => {
            let blocks = doc.blocks()[span(a, b)].to_vec();
            doc.insert_blocks(to.index(len + 1), blocks);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn a_page_is_written_as_it_was_read(source in source()) {
        let doc = Doc::read(&source);
        prop_assert_eq!(doc.source(), source.as_str());
        prop_assert!(doc.positions().eq((0..doc.blocks().len()).map(|ix| doc.place(ix))));
        for (ix, block) in doc.blocks().iter().enumerate() {
            prop_assert_eq!(&source[doc.place(ix)], block.source());
            let body = block.body();
            prop_assert_eq!(body.from.len(), body.text.len() + 1);
            prop_assert!(body.from.is_sorted() && *body.from.last().unwrap() <= block.source().len());
            for (at, letter) in body.text.char_indices().filter(|(_, c)| !c.is_whitespace()) {
                prop_assert!(block.source()[body.from[at]..].starts_with(letter));
            }
        }
    }

    #[test]
    fn words_and_their_looks_survive_markdown(rich in rich(SIGNS)) {
        prop_assert_eq!(read(&rich.write()).text, rich.text);
    }

    #[test]
    fn any_markdown_reads_and_reads_the_same_again(source in "[a-cé*_`~\\[\\]()!\\\\ ]{0,24}") {
        let rich = read(&source);
        prop_assert_eq!(read(&rich.write()).text, rich.text);
    }

    /// What an agent is asked about is what was selected, and what it puts in its place
    /// leaves the words around it alone.
    #[test]
    fn a_selection_is_whole_markdown(rich in rich("[a-cé🦀() ]{0,16}"), a in any::<Index>(), b in any::<Index>()) {
        let source = format!("first\n\n- {}\n\nlast", rich.write().replace('\n', " "));
        let doc = Doc::read(&source);
        let map = Map::new(&doc, 1).unwrap();
        let text = map.rich.text.clone();
        let mut ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        ends.push(text.len());
        let (a, b) = (*a.get(&ends), *b.get(&ends));
        let selected = a.min(b)..a.max(b);
        prop_assume!(!text[selected.clone()].trim().is_empty());
        let range = map.source(&text, selected.clone()).unwrap();
        let padded = format!("  {text} ");
        let shifted = selected.start + 2..selected.end + 2;
        prop_assert_eq!(map.source(&padded, shifted), Some(range.clone()));
        let words = map.words(&range).unwrap();
        prop_assert!(words.start <= selected.start && words.end >= selected.end);
        let mut new = source.clone();
        new.replace_range(range, "•");
        let again = Doc::read(&new);
        prop_assert_eq!(again.blocks().len(), 3);
        let again = Map::new(&again, 1).unwrap().rich.text;
        prop_assert_eq!(again, format!("{}•{}", &text[..words.start], &text[words.end..]));
    }

    /// What is on screen after any number of changes is what someone else reads.
    #[test]
    fn what_is_edited_reads_the_same(source in source(), ops in vec(op(), 1..12)) {
        let source = source.replace('\r', "");
        let mut doc = Doc::read(&source);
        for op in ops {
            let before = doc.source();
            run(&mut doc, op.clone());
            prop_assert!(doc.positions().eq((0..doc.blocks().len()).map(|ix| doc.place(ix))));
            let again = Doc::read(&doc.source());
            prop_assert_eq!(shape(&again), shape(&doc), "{:?}\n{:?}\n{:?}", op, before, doc.source());
        }
    }

    #[test]
    fn blocks_keep_their_names(source in source(), op in op()) {
        let mut doc = Doc::read(&source);
        let before = doc.clone();
        doc.adopt(&source);
        prop_assert_eq!(&doc.blocks(), &before.blocks());
        let mut other = before.clone();
        run(&mut other, op);
        doc.adopt(&other.source());
        prop_assert_eq!(doc.source(), other.source());
        let mut ids: Vec<_> = doc.blocks().iter().map(|b| b.id).collect();
        ids.sort_unstable();
        ids.dedup();
        prop_assert_eq!(ids.len(), doc.blocks().len());
    }
}

#[test]
fn bold_in_the_middle_is_written_as_people_do() {
    let mut rich = Rich::plain("one two three");
    rich.set(4..7, Mark::Bold, true);
    rich.set(4..13, Mark::Italic, true);
    assert_eq!(rich.write(), "one ***two** three*");
    rich.set(0..13, Mark::Italic, false);
    rich.set(0..3, Mark::Link("https://a.b".into()), true);
    assert_eq!(rich.write(), "[one](https://a.b) **two** three");
}

#[test]
fn pasting_many_numbers_moves_the_following_family_and_removing_them_moves_it_back() {
    let source = "98) first\n99) last\n    - child\n      - [x] leaf\n- stop\n7. a\n2. b\n";
    let mut doc = Doc::read(source);
    let last = doc.blocks()[1].id;
    let count = doc.insert_source(1, &"1. item\n".repeat(4096));
    assert_eq!(count, 4096);
    assert_eq!(doc.find(last), Some(count + 1));
    for ix in 1..=count {
        assert_eq!(doc.number(ix), 98 + ix as u32);
    }
    assert!(
        doc.source()
            .ends_with("4195) last\n      - child\n        - [x] leaf\n- stop\n7. a\n2. b\n")
    );
    assert_eq!(shape(&Doc::read(&doc.source())), shape(&doc));
    doc.remove(1..count + 1);
    assert_eq!(doc.source(), source);
}

#[test]
fn nested_numbers_restart_after_other_markers_without_breaking_the_outer_list() {
    let mut doc = Doc::read("9. first\n10. last");
    doc.insert_source(
        1,
        "1) parent\n   9. child\n   1. next\n      - leaf\n   - stop\n   7. again\n   1. more\n1. sibling",
    );
    assert_eq!(
        doc.source(),
        concat!(
            "9. first\n10) parent\n    9. child\n    10. next\n        - leaf\n",
            "    - stop\n    7. again\n    8. more\n11. sibling\n12. last"
        )
    );
    assert_eq!(shape(&Doc::read(&doc.source())), shape(&doc));
}

#[test]
fn filling_and_clearing_a_page_keeps_the_first_text_block() {
    let mut doc = Doc::read("");
    let first = doc.blocks()[0].id;
    let repeated = vec!["a line"; 4096].join("\n\n");
    let numbered = (0..4096)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    for text in [repeated, numbered] {
        for tail in ["", "\n\n"] {
            let source = format!("{text}{tail}");
            doc.adopt(&source);
            assert_eq!(doc.source(), source);
            assert_eq!(doc.blocks()[0].id, first);
            let last = doc.blocks().last().unwrap().id;
            doc.adopt("");
            assert_eq!(doc.source(), "");
            assert_eq!(doc.blocks().len(), 1);
            assert_eq!(doc.blocks()[0].id, first);
            assert_eq!(doc.find(last), None);
        }
    }
}

#[test]
fn changing_one_of_many_identical_blocks_keeps_the_others_in_place() {
    let source = "same\n\n".repeat(2048);
    let mut doc = Doc::read(&source);
    let ids = |doc: &Doc| doc.blocks().iter().map(|b| b.id).collect::<Vec<_>>();
    let before = ids(&doc);
    let mut edited = source.clone();
    edited.replace_range(doc.place(1000), "different");
    doc.adopt(&edited);
    assert_eq!(ids(&doc), before);
    let mut expanded = edited.clone();
    expanded.insert_str(doc.place(1000).start, "new\n\n");
    doc.adopt(&expanded);
    let mut after = ids(&doc);
    let inserted = after.remove(1000);
    assert!(!before.contains(&inserted));
    assert_eq!(after, before);
    doc.adopt(&edited);
    assert_eq!(ids(&doc), before);
    doc.adopt(&source);
    assert_eq!(ids(&doc), before);
}

#[test]
fn a_large_replacement_keeps_the_matching_blocks_between_changes() {
    let middle = "same\n\n".repeat(1024);
    let mut doc = Doc::read(&format!("first\n\n{middle}last"));
    let before = doc.clone();
    let source = format!("# added\n\nfirst\n\n{middle}edited");
    doc.adopt(&source);
    assert_eq!(doc.source(), source);
    assert_ne!(doc.blocks()[0].id, before.blocks()[0].id);
    assert!(
        doc.blocks()[1..]
            .iter()
            .zip(before.blocks())
            .all(|(a, b)| a.id == b.id)
    );
    let replaced = "unrelated\n\n".repeat(1024);
    doc.adopt(&replaced);
    assert_eq!(doc.source(), replaced);
    assert_eq!(doc.blocks()[512].id, before.blocks()[511].id);
}
