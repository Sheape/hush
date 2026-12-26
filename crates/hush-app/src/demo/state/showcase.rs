use super::*;
use hush_core::watch::{Outcome, Reading, Watch, WatchKind, WatchSpec};

pub(in crate::demo) fn populate(local: &mut View) {
    let mut b = Builder {
        ids: &mut Ids(1 << 32),
        now: Timestamp::now(),
        machine: local.daemon.as_ref().expect("local daemon").machine,
        state: std::mem::take(&mut local.state),
    };
    use WorkspaceKind::{Conversation, Experiment};
    for (i, (kind, title, prompt, reply, minutes, outcome)) in [
        (Conversation, "Why frame times spike", "What makes a frame hitch even at 60 fps?",
         "A single long frame can hide in the average. Plot frame times and look at the slowest 1% alongside GPU uploads.", 7, None),
        (Conversation, "A name for the renderer", "What would you name a renderer for underwater scenes?",
         "Lanternfish. It brings its own light.", 125, None),
        (Experiment, "Texture atlas playground", "Compare a shelf packer with a skyline packer.",
         "Skyline used one fewer atlas on the test set. The side-by-side preview is ready.", 18, None),
        (Experiment, "Trace viewer", "Try a timeline for texture uploads.",
         "The timeline groups uploads by frame. The busiest frame has 16 separate transfers.", 240, None),
        (Conversation, "Renderer releases", "Let me know when a stable renderer build lands.",
         "Lanternfish 0.9.1 is out. It fixes a stall on the first frame.", 23, Some(Outcome::Changed)),
        (Conversation, "Nightly builds", "Check the nightly build for failures.",
         "All 32 builds passed, including the Linux arm64 runner.", 9, Some(Outcome::Quiet)),
        (Conversation, "Shader benchmarks", "Summarize the latest shader benchmark run.",
         "All seven scenes held 60 fps. The underwater scene used 12 MB less memory.", 45, Some(Outcome::Report)),
    ].into_iter().enumerate() {
        let id = b.ids.next().into();
        let path = format!("/Users/robin/Library/Application Support/hush/workspaces/{id}");
        let mut project = Project::new_workspace(id, path, kind, title).expect("example project");
        project.created_at = b.ago(DAY);
        b.state.projects.insert(id, project);
        let age = minutes * MINUTE;
        let mut spec = [codex(), claude(), freehand()][i % 3].clone();
        spec.permission = Permission::Ask;
        let thread = b.thread(id, title, Orchestration::Solo { agent: spec.clone() }, age);
        let agent = b.agent(Cast {
            thread, parent: None, origin: AgentOrigin::Thread, role: "Lead", seed: 210 + i as u64,
            spec, status: AgentStatus::Done, task: None, activity: None, spent: 4,
        });
        b.state.agents.get_mut(&agent).unwrap().checkout = None;
        b.prompt(agent, age + MINUTE, prompt);
        b.says(agent, age, reply);
        let Some(outcome) = outcome else { continue };
        let mut watch = Watch::configure(WatchSpec {
            name: title.into(), instruction: prompt.into(), every_minutes: 60,
            kind: if outcome == Outcome::Report { WatchKind::Report } else { WatchKind::Change },
        }, None, b.now);
        watch.record(Reading { at: b.ago(age + HOUR), outcome: Outcome::Quiet, summary: "No change.".into() });
        watch.record(Reading { at: b.ago(age), outcome, summary: reply.into() });
        b.state.threads.get_mut(&thread).unwrap().watch = Some(watch);
    }
    let thread = b
        .state
        .threads
        .values()
        .find(|t| t.title == ORCHESTRATOR)
        .unwrap();
    let (id, lead) = (thread.id, thread.lead);
    b.state.requests.retain(|_, request| request.thread != id);
    for agent in b.state.agents.values_mut().filter(|a| a.thread == id) {
        agent.queued.clear();
        if agent.status == AgentStatus::Waiting {
            agent.status = AgentStatus::Working;
            agent.activity = Some("Running the upload benchmark".into());
        }
    }
    let transcript = b.state.transcripts.get_mut(&id).unwrap();
    if let Some(last) = transcript.items.last_mut() {
        last.streaming = false;
        last.body = ItemBody::Text { text: "The ring buffer is ready. A slice can be reused only after its fence has passed. That keeps two uploads from writing to the same region.".into() };
        last.reactions.push(Reaction::Like);
    }
    b.prompt(
        lead,
        18 * SECOND,
        "Can we keep the first frame smooth on older machines?",
    );
    b.says(lead, 14 * SECOND, "Yes. Start with the smallest mip level, then stream the detail as the camera gets closer. That puts the first frame on screen without waiting for the full texture.\n\nI put the **upload budget** and the remaining checks on our Page.");
    b.prompt(
        lead,
        10 * SECOND,
        "Does that also work for the cavern scene?",
    );
    b.says(
        lead,
        8 * SECOND,
        "Yes. The ring splits its odd-sized textures into smaller transfers.",
    );
    let turn = b.ids.next().into();
    let transcript = b.state.transcripts.get_mut(&id).unwrap();
    if let [.., head, question, answer] = transcript.items.as_mut_slice() {
        head.reactions.push(Reaction::Thanks);
        for item in [question, answer] {
            item.turn = Some(turn);
            item.reply_to = Some(head.id);
        }
    }
    local.state = b.state;
    let intro = "# Texture streaming\n\nShow the first frame as soon as the smallest texture fits. Stream finer detail as the camera moves closer.\n\n## Upload budget\n\nStart with **4 MiB per frame** and queue the rest.\n";
    crate::demo::page::save(local, id, 0, intro.into(), None).unwrap();
    let notes = format!(
        "{intro}\n| Scene | Budget | First mip |\n| --- | ---: | ---: |\n| Coast | 4 MiB | 5 |\n| Cavern | 2 MiB | 4 |\n\n### Before merging\n\n- [x] Check fence ordering\n- [ ] Measure the slowest frames on a cold cache\n- [ ] Repeat on the Linux worker\n"
    );
    crate::demo::page::save(local, id, 1, notes, Some(lead)).unwrap();
}
