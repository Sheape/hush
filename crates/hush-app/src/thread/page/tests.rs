use super::{
    passage::{Answer, Passage, questions},
    word_diff::{Kind, compare, places},
};
use hush_core::{
    ids::{AgentId, ItemId, ThreadId},
    time::Timestamp,
    transcript::{Item, ItemBody},
};
use proptest::{collection::vec, prelude::*};
use std::ops::Range;

fn page() -> impl Strategy<Value = String> {
    let line = prop_oneof![
        "[ \t]{0,3}(#{1,3} |> |- |\\* |- \\[[ x]\\] |[0-9]{1,3}\\. )?[a-zé🦀*`\\[\\]() ]{0,12}",
        Just("```".to_string()),
        Just("```passage".to_string()),
        Just(String::new()),
    ];
    vec(line, 1..8).prop_map(|lines| lines.join("\n"))
}

/// A page and a part of it.
fn selected() -> impl Strategy<Value = (String, Range<usize>)> {
    (
        page(),
        any::<prop::sample::Index>(),
        any::<prop::sample::Index>(),
    )
        .prop_map(|(page, a, b)| {
            let mut ends: Vec<usize> = page.char_indices().map(|(at, _)| at).collect();
            ends.push(page.len());
            let (a, b) = (*a.get(&ends), *b.get(&ends));
            (page, a.min(b)..a.max(b))
        })
}

fn item(agent: AgentId, body: ItemBody) -> Item {
    Item {
        id: ItemId::new(),
        agent,
        thread: ThreadId::new(),
        turn: None,
        at: Timestamp::now(),
        started_at: None,
        ended_at: None,
        reply_to: None,
        reactions: Default::default(),
        streaming: false,
        body,
    }
}

proptest! {
    #[test]
    fn a_passage_survives_its_way_through_the_chat(
        parts in vec(selected(), 1..4),
        asked in "[a-z?🦀 ]{0,20}",
    ) {
        let parts = parts.into_iter().filter(|(_, range)| !range.is_empty());
        let passages: Vec<_> = parts
            .map(|(page, range)| (Passage::new(7, &page, range.clone()).unwrap(), page, range))
            .collect();
        prop_assume!(!passages.is_empty());
        let mut text: Vec<String> = passages.iter().map(|(p, ..)| p.prompt()).collect();
        text.push(asked.clone());
        let agent = AgentId::new();
        let prompt = ItemBody::Prompt {
            text: text.join("\n\n"),
            images: Vec::new(),
            from: None,
        };
        let found = questions(&[item(agent, prompt)], |_| false);
        prop_assert_eq!(found.len(), passages.len());
        for (question, (passage, page, range)) in found.iter().zip(passages) {
            prop_assert_eq!(&question.passage, &passage);
            prop_assert_eq!(question.asked.as_str(), asked.trim());
            prop_assert_eq!(&question.answer, &Answer::None);
            prop_assert_eq!(question.passage.find(&page), Some(range));
        }
    }

    /// Whatever became of the page, only the same words are ever replaced.
    #[test]
    fn a_passage_is_found_only_where_its_words_are((page, range) in selected(), other in page()) {
        let passage = Passage::new(1, &page, range).unwrap();
        if let Some(found) = passage.find(&other) {
            prop_assert_eq!(&other[found], passage.text.as_str());
        }
    }

    #[test]
    fn a_comparison_has_both_texts(old in page(), new in page()) {
        let all = |words: &[(Kind, String)], not: Kind| -> String {
            let kept = words.iter().filter(|(kind, _)| *kind != not);
            kept.map(|(_, text)| text.as_str()).collect()
        };
        let words = compare(&old, &new);
        // Two that have little in common stand one below the other.
        if words.iter().any(|(kind, text)| *kind == Kind::Same && text != "\n") {
            prop_assert_eq!(all(&words, Kind::Added), old.clone());
            prop_assert_eq!(all(&words, Kind::Removed), new.clone());
        }
        prop_assert_eq!(places(&old, &new).is_empty(), old == new);
    }
}

/// Only what is near the window has fields, however far the user scrolled.
#[cfg(feature = "shots")]
#[gpui_kit::test]
async fn blocks_out_of_view_give_up_their_fields(cx: &mut gpui_kit::TestAppContext) {
    use super::block_editor::KEPT;
    use crate::{demo, nav, prefs::Prefs, shell::Shell};
    use gpui_kit::{AppContext as _, ListOffset, px, test::TestWindowExt as _};

    let thread = cx.update(|cx| {
        crate::init(Prefs::default(), cx);
        demo::install(cx);
        let route = demo::route("solo", cx).expect("a demo page");
        nav::go(route, cx);
        match route {
            nav::Route::Thread(thread) => thread,
            _ => panic!("a thread"),
        }
    });
    let opened = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, |window, cx| {
            cx.new(|cx| Shell::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    let page = cx.update(|cx| {
        let view = cx.global::<super::super::Views>().0[&thread].0.upgrade();
        let view = view.expect("the thread is shown");
        window.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.show(super::super::View::Page, cx);
                view.page(window, cx)
            })
        })
    });
    let page = page.expect("the window is open");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.show("a line\n\n".repeat(2000), window, cx)
        });
    })
    .unwrap();
    let mut most = 0;
    for (row, away) in [(3, 1980), (1999, 0)] {
        cx.update_window(window, |_, window, cx| {
            page.update(cx, |page, cx| {
                page.go(row, super::block_editor::To::End, window, cx)
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        for item_ix in (0..=away).step_by(20) {
            cx.update_window(window, |_, window, cx| {
                page.update(cx, |page, cx| {
                    page.list.scroll_to(ListOffset {
                        item_ix,
                        offset_in_item: px(0.),
                    });
                    cx.notify();
                });
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
            most = most.max(cx.update(|cx| page.read(cx).items.len()));
        }
        cx.update_window(window, |_, window, cx| {
            window.within("page-blocks").input(" still here", cx);
        })
        .unwrap();
        for _ in 0..5 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(16));
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
        }
        cx.update(|cx| {
            let page = page.read(cx);
            assert_eq!(page.here(), Some(row));
            assert_eq!(page.doc.blocks()[row].source(), "a line still here");
            let block = page.list.bounds_for_item(row).expect("active block");
            let visible = page.list.viewport_bounds();
            assert!(
                block.bottom() > visible.top() && block.top() < visible.bottom(),
                "row {row} stayed offscreen at {:?}",
                page.list.logical_scroll_top()
            );
        });
    }
    assert!(most > 20 && most <= KEPT + 80, "{most}");
}
