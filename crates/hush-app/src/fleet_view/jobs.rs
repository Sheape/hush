//! Commands that run on a machine for agents, and what they print.

use super::FleetView;
use crate::{
    fleet::{self, DaemonId, FleetExt as _, Of, Topic, Watching},
    theme::ActiveHush as _,
    ui::{
        AgentAvatar, Answers as _, AvatarSize, ForFingers as _, Markdown, copy_button, fmt, status,
        without_escapes,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, Size, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    fleet::{Job, JobState, command_line},
    ids::{JobId, MachineId},
    time::Timestamp,
};
use hush_protocol::Request;

/// Finished jobs shown before asking for more.
const RECENT: usize = 3;

pub fn list(
    machine: MachineId,
    view: &FleetView,
    cx: &mut Context<FleetView>,
) -> Option<impl IntoElement + use<>> {
    let faint = cx.hush().faint;
    let fleet = cx.fleet();
    let mut jobs: Vec<Of<Job>> = fleet.jobs().filter(|j| j.machine == machine).collect();
    if jobs.is_empty() {
        return None;
    }
    // Running ones first, then the newest.
    jobs.sort_by_key(|j| (j.state.is_over(), std::cmp::Reverse(j.started_at)));
    let active = jobs.iter().filter(|j| !j.state.is_over()).count();
    let all = view.all_jobs.contains(&machine);
    let shown = if all { jobs.len() } else { active + RECENT };
    let more = jobs.len().saturating_sub(shown);
    let rows: Vec<Row> = jobs
        .iter()
        .take(shown)
        .map(|job| Row {
            daemon: job.daemon,
            job: job.it.clone(),
            seed: job
                .agent
                .and_then(|a| fleet.agent(a))
                .map(|a| a.persona.avatar_seed),
        })
        .collect();
    let rows: Vec<AnyElement> = rows
        .into_iter()
        .map(|row| {
            let output = view.outputs.get(&row.job.id).cloned();
            row.element(output, cx)
        })
        .collect();
    let toggle = (more > 0 || all && jobs_exceed(machine, cx)).then(|| {
        Button::new(("more-jobs", machine.as_uuid().as_u128() as u64))
            .for_fingers(cx)
            .ghost()
            .xsmall()
            .label(if all {
                "Show fewer".to_string()
            } else {
                format!("Show {more} more")
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.all_jobs.remove(&machine) {
                    this.all_jobs.insert(machine);
                }
                cx.notify();
            }))
    });
    Some(
        v_flex()
            .child(
                h_flex()
                    .h(px(24.))
                    .justify_between()
                    .text_xs()
                    .text_color(faint)
                    .child(div().font_medium().child("Jobs"))
                    .children(toggle),
            )
            .children(rows),
    )
}

fn jobs_exceed(machine: MachineId, cx: &App) -> bool {
    let fleet = cx.fleet();
    let over = fleet
        .jobs()
        .filter(|j| j.machine == machine && j.state.is_over());
    over.count() > RECENT
}

struct Row {
    daemon: DaemonId,
    job: Job,
    seed: Option<u64>,
}

impl Row {
    fn element(self, output: Option<Entity<Output>>, cx: &Context<FleetView>) -> AnyElement {
        let Self { daemon, job, seed } = self;
        let id = job.id;
        let key = id.as_uuid().as_u128() as u64;
        let (tone, words) = status::job(&job.state);
        let color = tone.color(cx);
        let quiet = cx.theme().muted_foreground;
        let (hover, ring) = (cx.theme().muted, cx.theme().ring);
        let command = SharedString::from(command_line(&job.argv));
        let open = output.is_some();
        let over = job.state.is_over();
        // Drawn anew with every reading, so this needs no clock of its own.
        let end = job.ended_at.unwrap_or_else(Timestamp::now);
        let time = fmt::duration(end.since(job.started_at));
        let reason = match &job.state {
            JobState::Failed { reason } => Some(reason.clone()),
            _ => None,
        };
        let asked = command.clone();
        v_flex()
            .child(
                h_flex()
                    .id(("job", key))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("{command}, {words}"))
                    .aria_expanded(open)
                    .tab_index(0)
                    .h(px(30.))
                    .for_fingers(cx)
                    .mx(px(-6.))
                    .px(px(5.))
                    .gap_2()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(transparent_black())
                    .cursor_pointer()
                    .hover(|this| this.bg(hover))
                    .focus_visible(|this| this.border_color(ring))
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall()
                        .text_color(quiet),
                    )
                    .children(seed.map(|s| AgentAvatar::from_seed(s).size(AvatarSize::Small)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(12.))
                            .child(command.clone()),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(6.))
                            .text_xs()
                            .child(div().text_color(color).child(words))
                            .child(div().text_color(quiet).child(time)),
                    )
                    .when(!over, |this| {
                        this.child(
                            Button::new(("cancel-job", key))
                                .for_fingers(cx)
                                .ghost()
                                .xsmall()
                                .icon(IconName::X)
                                .accessibility_label("Cancel this job")
                                .tooltip("Cancel this job")
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    cancel(daemon, id, asked.clone(), window, cx);
                                }),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_output(daemon, id, cx)),
                    ),
            )
            .children(reason.map(|reason| {
                div()
                    .pl_5()
                    .pb_1()
                    .text_xs()
                    .text_color(cx.hush().failed)
                    .child(Markdown::new(("job-reason", key), reason))
            }))
            .children(output)
            .into_any_element()
    }
}

fn cancel(daemon: DaemonId, job: JobId, command: SharedString, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        alert
            .title("Cancel this job?")
            .description(format!("{command} stops, and its agent is told."))
            .answers("Keep running", "Cancel job", ButtonVariant::Danger, cx)
            .on_ok(move |_, _, cx| {
                cx.send(daemon, Request::CancelJob { job });
                true
            })
    });
}

/// Lines and bytes looked at of a long log. Its end is what matters while it runs.
const LINES: usize = 2_000;
const BYTES: usize = 256 << 10;
const LINE: f32 = 18.;
const SHOWN: f32 = 11.;

/// What a job prints, as it prints it. Follows the end until the reader scrolls up.
pub struct Output {
    daemon: DaemonId,
    job: JobId,
    lines: Vec<SharedString>,
    /// Of the line that says how far there is to scroll sideways.
    longest: usize,
    /// Something came before the first line.
    cut: bool,
    scroll: UniformListScrollHandle,
    _watch: Watching,
    _subscription: Subscription,
}

impl Output {
    pub fn new(daemon: DaemonId, job: JobId, cx: &mut Context<Self>) -> Self {
        let mut output = Self {
            daemon,
            job,
            lines: Vec::new(),
            longest: 0,
            cut: false,
            scroll: UniformListScrollHandle::new(),
            _watch: cx.follow_job(daemon, job),
            _subscription: fleet::on_change(
                [Topic::Log(job), Topic::Jobs],
                cx,
                |this: &mut Self, _, cx| this.refresh(cx),
            ),
        };
        output.refresh(cx);
        output
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let at_end = self.scroll.is_scrolled_to_end().unwrap_or(true);
        let fleet = cx.fleet();
        let log = fleet.job_log(self.job);
        let (lines, cut) = log.map_or((Vec::new(), false), |log| {
            let mut from = log.text.len().saturating_sub(BYTES);
            while !log.text.is_char_boundary(from) {
                from += 1;
            }
            let text = &log.text[from..];
            let lines = text.trim_end().lines().rev().take(LINES);
            let mut lines: Vec<SharedString> = lines.map(|l| without_escapes(l).into()).collect();
            lines.reverse();
            let cut = log.start > 0 || from > 0 || lines.len() == LINES;
            (lines, cut)
        });
        drop(fleet);
        let longest = (0..lines.len()).max_by_key(|i| lines[*i].chars().count());
        self.longest = longest.unwrap_or_default();
        self.lines = lines;
        self.cut = cut;
        if at_end {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }
}

impl Render for Output {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fleet = cx.fleet();
        let running = fleet
            .jobs()
            .any(|j| j.id == self.job && j.daemon == self.daemon && !j.state.is_over());
        let quiet = cx.theme().muted_foreground;
        let count = self.lines.len();
        let height = (count as f32).clamp(1., SHOWN) * LINE + 16.;
        let note = |text: &'static str| {
            div()
                .px_3()
                .text_color(quiet)
                .child(text)
                .into_any_element()
        };
        let text = if count > 0 {
            uniform_list(
                "lines",
                count,
                cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, _| {
                    this.lines[range]
                        .iter()
                        .map(|line| {
                            div()
                                .h(px(LINE))
                                .px_3()
                                .whitespace_nowrap()
                                .child(line.clone())
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .size_full()
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(Some(self.longest))
            .track_scroll(&self.scroll)
            .into_any_element()
        } else if running {
            note("Nothing printed yet")
        } else {
            note("It printed nothing, or its output is no longer kept.")
        };
        let job = self.job;
        v_flex()
            .id("job-output")
            .test_support()
            .relative()
            .mb_2()
            .ml_5()
            .rounded(cx.theme().radius)
            .bg(cx.theme().background)
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(11.5))
            .line_height(px(LINE))
            .child(
                div()
                    .h(px(height))
                    .py_2()
                    .vertical_scrollbar(&self.scroll)
                    .horizontal_scrollbar(&self.scroll)
                    .child(text),
            )
            .when(self.cut, |this| {
                this.child(
                    div()
                        .px_3()
                        .pb_1()
                        .text_xs()
                        .text_color(quiet)
                        .child(format!("Only the last {count} lines are shown.")),
                )
            })
            .when(count > 0, |this| {
                this.child(div().absolute().top_1().right_3().child(
                    copy_button("copy-output", Size::XSmall, cx).value_fn(move |_, cx| {
                        let log = cx.fleet().job_log(job).map(|l| l.text.clone());
                        log.unwrap_or_default().into()
                    }),
                ))
            })
    }
}
