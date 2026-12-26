//! Properties the rest of hush relies on.

use hush_core::{
    agent::{Message, Persona},
    event::Event,
    fleet::CoreSet,
    ids::*,
    limits::{LimitWindow, Pace},
    project::{Link, LinkKind},
    state::{State, Transcript},
    time::Timestamp,
    transcript::{Item, ItemBody},
};
use proptest::prelude::*;

fn text_item(id: ItemId, thread: ThreadId, text: &str) -> Item {
    Item {
        id,
        agent: AgentId::from(uuid::Uuid::nil()),
        thread,
        turn: None,
        at: Timestamp(0),
        started_at: None,
        ended_at: None,
        reactions: Vec::new(),
        reply_to: None,
        streaming: true,
        body: ItemBody::Text { text: text.into() },
    }
}

proptest! {
    /// Replaying any stretch of a stream, as happens on reconnect, changes nothing,
    /// and losing part of it is always noticed.
    #[test]
    fn streamed_text_survives_replay_and_detects_loss(
        parts in prop::collection::vec("\\PC{1,8}", 1..20),
        from in any::<prop::sample::Index>(),
        lost in any::<prop::sample::Index>(),
    ) {
        let (thread, id) = (ThreadId::new(), ItemId::new());
        let open = || {
            let mut s = State::default();
            s.transcripts.insert(thread, Transcript::default());
            s.apply(Event::Item { item: text_item(id, thread, "") }).unwrap();
            s
        };
        let mut offset = 0;
        let deltas: Vec<Event> = parts.iter().map(|text| {
            let e = Event::ItemDelta { item: id, thread, offset, text: text.clone() };
            offset += text.len() as u64;
            e
        }).collect();

        let mut state = open();
        let again = &deltas[from.index(deltas.len())..];
        for e in deltas.iter().chain(again) {
            state.apply(e.clone()).unwrap();
        }
        let whole = ItemBody::Text { text: parts.concat() };
        prop_assert_eq!(&state.transcripts[&thread].items[0].body, &whole);

        let lost = lost.index(deltas.len());
        let mut state = open();
        let kept = deltas.iter().enumerate().filter(|(i, _)| *i != lost).map(|(_, e)| e);
        let noticed = kept.map(|e| state.apply(e.clone())).any(|r| r.is_err());
        prop_assert_eq!(noticed, lost + 1 < deltas.len());
    }

    /// Items end up in creation order however they arrive, once each.
    #[test]
    fn transcripts_sort_and_deduplicate(order in Just((0..12usize).collect::<Vec<_>>()).prop_shuffle()) {
        let thread = ThreadId::new();
        let ids: Vec<ItemId> = (0..12).map(|_| ItemId::new()).collect();
        let mut state = State::default();
        state.transcripts.insert(thread, Transcript::default());
        for i in order.iter().chain(&order) {
            state.apply(Event::Item { item: text_item(ids[*i], thread, "x") }).unwrap();
        }
        let got: Vec<ItemId> = state.transcripts[&thread].items.iter().map(|i| i.id).collect();
        prop_assert_eq!(got, ids);
    }

    #[test]
    fn core_sets_round_trip(cores in prop::collection::btree_set(0u16..512, 0..64)) {
        let set: CoreSet = cores.iter().copied().collect();
        let back: CoreSet = set.to_string().parse().unwrap();
        prop_assert_eq!(back.iter().collect::<Vec<_>>(), cores.into_iter().collect::<Vec<_>>());
    }

    /// Core lists reach `taskset` and `systemd-run`, so whatever is accepted must be
    /// nothing but numbers and separators.
    #[test]
    fn core_sets_reject_anything_else(text in "\\PC{0,16}") {
        if let Ok(set) = text.parse::<CoreSet>() {
            prop_assert!(set.to_string().bytes().all(|b| b.is_ascii_digit() || b",-".contains(&b)));
            prop_assert!(set.len() <= 4096);
        }
    }

    /// Using more never improves the pace, and waiting never worsens it.
    #[test]
    fn pace_is_monotonic(used in 0f32..100.0, more in 0f32..50.0, at in 0i64..18_000_000, later in 0i64..9_000_000) {
        let rank = |p| match p { Pace::Under => 0, Pace::OnPace => 1, Pace::Ahead => 2, Pace::Exhausted => 3 };
        let window = |used: f32| LimitWindow {
            label: "Session".into(),
            used_percent: used,
            resets_at: Some(Timestamp(18_000_000)),
            length_secs: Some(18_000),
        };
        let pace = |used, at| rank(window(used).pace(Timestamp(at)).unwrap());
        prop_assert!(pace(used + more, at) >= pace(used, at));
        prop_assert!(pace(used, at + later) <= pace(used, at));
        prop_assert_eq!(window(used).left_percent(Timestamp(18_000_000)), 100.0);
    }

    #[test]
    fn personas_never_share_a_name(seeds in prop::collection::vec(any::<u64>(), 1..150)) {
        let mut names: Vec<String> = vec![];
        for seed in seeds {
            let p = Persona::generate(seed, names.iter().map(String::as_str));
            prop_assert!(!names.contains(&p.name));
            names.push(p.name);
        }
    }

    /// A link is handed to the system to open, so only web addresses may pass.
    #[test]
    fn links_are_web_addresses(text in "[a-z]{0,8}:?/{0,3}\\PC{0,24}") {
        if let Some(link) = Link::new(&text, None) {
            prop_assert!(link.url.starts_with("https://") || link.url.starts_with("http://"));
            prop_assert!(!link.url.contains(char::is_whitespace));
            prop_assert!(!link.label().is_empty());
        }
    }

    #[test]
    fn github_links_are_recognised(owner in "[a-z][a-z0-9-]{0,12}", repo in "[a-z][a-z0-9._-]{0,12}", n in 1u32..99999, tail in "(/files|#issuecomment-1|\\?a=b)?") {
        let pr = Link::new(&format!("https://github.com/{owner}/{repo}/pull/{n}{tail}"), None).unwrap();
        prop_assert_eq!(pr.kind(), LinkKind::PullRequest);
        prop_assert_eq!(pr.label(), format!("{owner}/{repo}#{n}"));
        let issue = Link::new(&format!("https://github.com/{owner}/{repo}/issues/{n}"), None).unwrap();
        prop_assert_eq!(issue.kind(), LinkKind::Issue);
    }
}

/// Its "always" was only a yes, which says nothing about how far that goes.
#[test]
fn a_request_stored_by_an_older_hush_still_loads() {
    let old = r#"{"kind":"approval","title":"ls","detail":null,"can_always_allow":true}"#;
    let expected = hush_core::request::RequestBody::Approval {
        title: "ls".into(),
        detail: None,
        always: None,
    };
    assert_eq!(
        serde_json::from_str::<hush_core::request::RequestBody>(old).unwrap(),
        expected
    );
}

#[test]
fn queued_messages_survive_a_change_of_prompt_format() {
    let old = r#"[{"from":null,"text":"one"},{"from":null,"text":"two","kind":"step"}]"#;
    let mut queue: Vec<Message> = serde_json::from_str(old).unwrap();
    queue.push(Message::first_step(
        "three".into(),
        vec![],
        Some("A different format".into()),
    ));
    let saved = serde_json::to_string(&queue).unwrap();
    let read: Vec<Message> = serde_json::from_str(&saved).unwrap();
    assert_eq!(read, queue);
    let drafts: Vec<_> = read.iter().filter_map(Message::user_text).collect();
    assert_eq!(drafts, ["one", "two", "three"]);
}
