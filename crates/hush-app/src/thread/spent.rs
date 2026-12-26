//! What a thread spent, and who pays: most of it is often covered by a plan. The state
//! holds sums only, so who pays is asked of the thread's daemon.

use crate::{
    fleet::FleetExt as _,
    theme::ActiveHush as _,
    ui::{SectionHeader, fmt},
    usage::{self, Kind, ledger::Sums},
};
use gpui_kit::{
    component::{ActiveTheme as _, h_flex, tooltip::Tooltip, v_flex},
    prelude::*,
    *,
};
use hush_core::{
    ids::{AgentId, ThreadId},
    time::Timestamp,
    usage::UsageTotal,
};
use hush_protocol::{
    Request, Response,
    usage::{Group, Query},
};
use std::{collections::HashMap, time::Duration};

/// Agents report usage many times a minute; who pays is asked less often.
const PACE: Duration = Duration::from_secs(5);

pub struct Spent {
    thread: ThreadId,
    /// `None` until the daemon has answered.
    agents: Option<HashMap<AgentId, Sums>>,
    /// The sum there was when it was last asked, and whether the daemon was connected.
    asked: Option<(UsageTotal, bool)>,
    asking: Option<Task<()>>,
}

impl Spent {
    pub fn new(thread: ThreadId) -> Self {
        Self {
            thread,
            agents: None,
            asked: None,
            asking: None,
        }
    }

    fn now(&self, cx: &App) -> Option<(UsageTotal, bool)> {
        let fleet = cx.fleet();
        let online = fleet.thread(self.thread)?.online;
        Some((fleet.thread_usage(self.thread), online))
    }

    /// Ask again if more was spent. Called when it is drawn, so nothing is asked for a
    /// thread nobody looks at.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.asking.is_some() {
            return;
        }
        let now = self.now(cx);
        if self.asked == now {
            return;
        }
        self.asked = now;
        let thread = cx
            .fleet()
            .thread(self.thread)
            .map(|t| (t.daemon, t.created_at));
        let Some((daemon, from)) = thread else {
            return;
        };
        let query = Query {
            from,
            // The daemon's clock may be ahead.
            to: Timestamp::now().plus(Duration::from_secs(86_400)),
            by: vec![Group::Agent, Group::OnPlan],
            utc_offset_secs: 0,
            project: None,
            thread: Some(self.thread),
        };
        let answer = cx.call(daemon, Request::Usage(query));
        self.asking = Some(cx.spawn(async move |this, cx| {
            // Without an answer the last one stays.
            if let Ok(Response::Usage { rows }) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    let mut agents: HashMap<AgentId, Sums> = HashMap::new();
                    for row in rows {
                        if let Some(agent) = row.agent {
                            let sums = Sums::of(row.on_plan, row.total);
                            agents.entry(agent).or_default().merge(&sums);
                        }
                    }
                    // The whole panel redraws with this, so only if there is news.
                    if this.agents.as_ref() != Some(&agents) {
                        this.agents = Some(agents);
                        cx.notify();
                    }
                });
            }
            cx.background_executor().timer(PACE).await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                if this.asked != this.now(cx) {
                    cx.notify(); // whoever shows it calls `refresh`
                }
            });
        }));
    }

    /// Who pays for what one agent spent, in words.
    pub fn by(&self, agent: AgentId) -> Option<String> {
        let sums = self.agents.as_ref()?.get(&agent)?;
        Some(usage::in_words(sums, usage::ledger::Measure::Cost))
    }

    pub fn section(&self, cx: &App) -> AnyElement {
        let all = cx.fleet().thread_usage(self.thread);
        let tokens = all.tokens;
        let part = |label: &'static str, n: u64| {
            row(label, fmt::tokens(n), cx)
                .h(px(18.))
                .pl_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
        };
        v_flex()
            .w_full()
            .child(SectionHeader::new("This thread"))
            .child(row("Tokens", fmt::tokens(tokens.total()), cx))
            .when(tokens.total() > 0, |this| {
                this.child(part("New input", tokens.input + tokens.cache_write))
                    .child(part("Read from cache", tokens.cache_read))
                    .child(part("Output", tokens.output))
            })
            .children(self.costs(&all, cx))
            .into_any_element()
    }

    /// Money paid and value covered never share a line.
    fn costs(&self, all: &UsageTotal, cx: &App) -> Vec<AnyElement> {
        let known = |total: &UsageTotal| total.micro_usd > 0 || total.unpriced;
        if !known(all) {
            return vec![cost("Cost", "None yet".into(), None, None, cx)];
        }
        let worth = |total: &UsageTotal| usage::cost(total).unwrap_or_default();
        let mut sums = Sums::default();
        let agents = self.agents.iter().flat_map(HashMap::values);
        agents.for_each(|agent| sums.merge(agent));
        let kinds = usage::kinds(&sums).filter(|kind| known(kind.of(&sums)));
        let why = usage::explanation(&sums);
        let line = |kind: Kind| {
            let value = worth(kind.of(&sums));
            let meaning = (kind != Kind::Paid).then(|| kind.meaning());
            cost(kind.label(), value, meaning, why.clone(), cx)
        };
        let lines: Vec<AnyElement> = kinds.map(line).collect();
        if lines.is_empty() {
            // The daemon has not said yet who pays.
            return vec![cost("At API prices", worth(all), None, None, cx)];
        }
        lines
    }
}

fn row(label: &'static str, value: String, cx: &App) -> Div {
    h_flex()
        .h(px(22.))
        .justify_between()
        .child(div().text_color(cx.theme().muted_foreground).child(label))
        .child(value)
}

fn cost(
    label: &'static str,
    value: String,
    meaning: Option<&'static str>,
    why: Option<String>,
    cx: &App,
) -> AnyElement {
    v_flex()
        .id(label)
        .test_support()
        .role(Role::Group)
        .aria_label(format!("{label}: {value}"))
        .child(row(label, value, cx))
        .children(meaning.map(|meaning| div().text_xs().text_color(cx.hush().faint).child(meaning)))
        .when_some(why, |this, why| {
            this.tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
        })
        .into_any_element()
}
