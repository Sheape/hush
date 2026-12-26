//! Requests from clients.

use super::{Answered, Caller, ConnId, Hub, PAGE, session::choice};
use base64::Engine;
use hush_core::{
    agent::*,
    event::Event,
    ids::*,
    orchestration::Orchestration,
    project::{Link, Project, Thread},
    request::{Answer, RequestBody},
    state::Transcript,
    time::Timestamp,
    transcript::Item,
};
use hush_harness::Command;
use hush_protocol::*;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

type Outcome = Result<Response, Failure>;

fn invalid(message: impl Into<String>) -> Failure {
    Failure::new(ErrorCode::Invalid, message)
}

pub(super) fn not_found(what: &str) -> Failure {
    Failure::new(
        ErrorCode::NotFound,
        format!("That {what} no longer exists."),
    )
}

fn page_result(result: hush_store::Result<page::Page>) -> Result<page::Page, Failure> {
    use hush_store::Error;
    match result {
        Ok(page) => Ok(page),
        Err(Error::UnknownThread(_)) => Err(not_found("thread")),
        Err(Error::UnknownRevision) => Err(not_found("page revision")),
        Err(Error::UnknownAttachment) => Err(not_found("page attachment")),
        Err(Error::InvalidPageAgent) => Err(invalid("Choose an agent from this thread.")),
        Err(Error::PageTooLarge) => Err(invalid("Shorten the page to 256 KiB or less.")),
        Err(Error::OutdatedPage) => Err(Failure::new(
            ErrorCode::Outdated,
            "The page changed. Review the latest revision before saving.",
        )),
        Err(e) => Err(Failure::new(ErrorCode::Failed, e.to_string())),
    }
}

impl Hub {
    pub(super) fn save_page(
        &mut self,
        thread: ThreadId,
        base: u64,
        markdown: String,
        agent: Option<AgentId>,
        origin: Option<ConnId>,
    ) -> Result<page::Page, Failure> {
        let page = page_result(self.store.save_page(thread, base, markdown, agent))?;
        self.collect_page_media(false);
        self.push(Push::PageChanged { thread }, Some(thread), origin);
        Ok(page)
    }

    pub(super) fn call(&mut self, conn: ConnId, caller: Caller, request: Request, reply: Answered) {
        if let Some(later) = self.saving.get_mut(&conn) {
            // What a client asks for is done in the order it asked.
            return later.push((caller, request, reply));
        }
        let outcome = match (caller, request) {
            (Caller::Agent(agent), Request::Tool(tool)) => return self.tool(agent, tool, reply),
            (Caller::Agent(_), _) | (Caller::User, Request::Tool(_)) => Err(Failure::new(
                ErrorCode::Forbidden,
                "This connection may not make that request.",
            )),
            (Caller::User, request) => match request {
                Request::AddProject {
                    path,
                    name,
                    trusted,
                } => return self.add_project(path, name, trusted, reply),
                Request::CreateWorkspace { kind, name } => {
                    return self.create_workspace(kind, name, reply);
                }
                Request::SetWorkspace { project, kind } => self.set_workspace(project, kind),
                Request::UpdateProject {
                    project,
                    name,
                    trusted,
                    archived,
                } => self.update_project(project, name, trusted, archived),
                Request::ListFolders { path } => {
                    let work = tokio::task::spawn_blocking(move || list_folders(path));
                    return self.follow_up(work, |_, listed| drop(reply.send(listed.flatten())));
                }
                Request::CreateThread {
                    project,
                    title,
                    orchestration,
                    prompt,
                    images,
                    worktree,
                } => {
                    let checked = self.check_new_thread(project, &orchestration, &prompt);
                    if let Err(e) = checked {
                        return drop(reply.send(Err(e)));
                    }
                    return self.with_images(conn, images, reply, move |hub, images, reply| {
                        let mode = orchestration;
                        hub.create_thread(project, title, mode, prompt, images, worktree, reply);
                    });
                }
                Request::UpdateThread {
                    thread,
                    title,
                    archived,
                    links,
                } => self.update_thread(thread, title, archived, links),
                Request::SetWatch { thread, spec } => self.set_watch(thread, spec),
                Request::PauseWatch { thread, paused } => self.pause_watch(thread, paused),
                Request::CheckWatch { thread } => self.check_watch(thread),
                Request::DeleteThread { thread } => self.delete_thread(thread),
                Request::OpenThread { thread } => self.open_thread(conn, thread),
                Request::CloseThread { thread } => {
                    if let Some(client) = self.clients.get_mut(&conn) {
                        client.threads.remove(&thread);
                    }
                    Ok(Response::Done)
                }
                Request::CloseJobOutput { job } => {
                    self.jobs.close_output(conn, job);
                    Ok(Response::Done)
                }
                Request::OlderItems { thread, before } => self.page(thread, Some(before)),
                Request::SetPageSharing { thread, enabled } => {
                    self.set_page_sharing(thread, enabled)
                }
                Request::StartPageUpload { thread, name, len } => {
                    self.start_upload(conn, thread, name, len)
                }
                Request::UploadPageChunk {
                    thread,
                    id,
                    offset,
                    data,
                } => return self.upload_chunk(conn, thread, id, offset, data, reply),
                Request::CancelPageUpload { thread, id } => self.cancel_upload(conn, thread, id),
                Request::ReadPageAttachment { thread, id } => self
                    .attachment(thread, id)
                    .map(|attachment| Response::PageAttachment { attachment }),
                Request::ReadPageChunk { thread, id, offset } => {
                    return self.read_chunk(thread, id, offset, reply);
                }
                Request::ReadPage { thread, revision } => {
                    page_result(self.store.read_page(thread, revision))
                        .map(|page| Response::Page { page })
                }
                Request::SavePage {
                    thread,
                    base,
                    markdown,
                    agent,
                } => self
                    .save_page(thread, base, markdown, agent, Some(conn))
                    .map(|page| Response::Page { page }),
                Request::Search { text } => match self.store.search(&text, 50) {
                    Ok(hits) => Ok(Response::SearchHits { hits }),
                    Err(e) => Err(Failure::new(ErrorCode::Failed, e.to_string())),
                },
                Request::React {
                    thread,
                    item,
                    reaction,
                    active,
                } => self.message_item(thread, item).map(|mut item| {
                    if item.set_reaction(reaction, active) {
                        self.commit(vec![Event::Item { item }]);
                    }
                    Response::Done
                }),
                Request::StartWorker {
                    parent,
                    worker,
                    task,
                } => self.start_worker(parent, worker, task),
                Request::Send {
                    agent,
                    text,
                    images,
                } => return self.send(conn, agent, None, text, images, reply),
                Request::ReplyTo {
                    agent,
                    head,
                    text,
                    images,
                } => return self.send(conn, agent, Some(head), text, images, reply),
                Request::RemoveQueued { agent, message } => self.remove_queued(agent, message),
                Request::Interrupt { agent } => self.not_native(agent).map(|()| {
                    let thread = self.state.agents[&agent].thread;
                    let _ = self.pause_watch(thread, true);
                    self.interrupt(agent);
                    Response::Done
                }),
                Request::StopThread { thread } => self.known_thread(thread).map(|()| {
                    self.stop_thread(thread);
                    Response::Done
                }),
                Request::Answer { request, answer } => self.answer_request(request, answer),
                Request::SetAgent {
                    agent,
                    model,
                    effort,
                    permission,
                } => self.set_agent(agent, model, effort, permission),
                Request::RenameAgent {
                    agent,
                    name,
                    avatar_seed,
                } => self.rename_agent(agent, name, avatar_seed),
                Request::Usage(query) => match self.store.usage(&query) {
                    Ok(rows) => Ok(Response::Usage { rows }),
                    Err(e) => Err(Failure::new(ErrorCode::Failed, e.to_string())),
                },
                Request::RefreshHarnesses => return self.refresh_harnesses(Some(reply)),
                Request::RefreshLimits => return self.refresh_limits(Some(reply)),
                request => return self.fleet_call(conn, request, reply),
            },
        };
        let _ = reply.send(outcome);
    }

    // Projects ---------------------------------------------------------------------

    fn add_project(&mut self, path: String, name: Option<String>, trusted: bool, reply: Answered) {
        let look = move || {
            let full = expand(&path);
            let full = full
                .canonicalize()
                .map_err(|e| invalid(format!("{}: {e}", full.display())))?;
            if !full.is_dir() {
                return Err(invalid(format!("{} is not a folder.", full.display())));
            }
            let is_git = crate::git::checkout(&full).is_some();
            Ok((full, is_git))
        };
        self.spawn_blocking(look, move |hub, found| {
            let added = found
                .flatten()
                .and_then(|(folder, is_git)| hub.add_folder(&folder, is_git, name, trusted));
            let _ = reply.send(added);
        });
    }

    fn add_folder(
        &mut self,
        full: &Path,
        is_git: bool,
        name: Option<String>,
        trusted: bool,
    ) -> Outcome {
        let path = full.display().to_string();
        if let Some(known) = self
            .state
            .projects
            .values()
            .find(|p| p.path == path)
            .map(|p| p.id)
        {
            self.update_project(known, name, trusted.then_some(true), Some(false))?;
            self.look_at_project(known);
            return Ok(Response::Project { project: known });
        }
        let folder = full.file_name().map(|n| n.to_string_lossy().into_owned());
        let project = Project {
            id: ProjectId::new(),
            name: name.or(folder).unwrap_or_else(|| path.clone()),
            workspace: None,
            path,
            is_git,
            trusted,
            created_at: Timestamp::now(),
            archived: false,
        };
        let id = project.id;
        self.commit(vec![Event::Project { project }]);
        Ok(Response::Project { project: id })
    }

    fn update_project(
        &mut self,
        id: ProjectId,
        name: Option<String>,
        trusted: Option<bool>,
        archived: Option<bool>,
    ) -> Outcome {
        let mut project = self
            .state
            .projects
            .get(&id)
            .ok_or_else(|| not_found("project"))?
            .clone();
        project.name = name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(project.name);
        project.trusted = trusted.unwrap_or(project.trusted);
        project.archived = archived.unwrap_or(project.archived);
        let halt = !project.trusted || project.archived;
        self.commit(vec![Event::Project { project }]);
        if halt {
            let threads: Vec<_> = self
                .state
                .threads
                .values()
                .filter(|t| t.project == id && t.watch.is_some())
                .map(|t| t.id)
                .collect();
            for thread in threads {
                self.halt_watch(thread);
            }
        }
        Ok(Response::Done)
    }

    /// The user or an agent may have made the folder a repository, or removed that.
    pub(super) fn look_at_project(&self, id: ProjectId) {
        let Some(path) = self.state.projects.get(&id).map(|p| p.path.clone()) else {
            return;
        };
        let look = move || crate::git::checkout(Path::new(&path)).is_some();
        self.spawn_blocking(look, move |hub, is_git| {
            let project = hub.state.projects.get(&id).cloned();
            if let (Ok(is_git), Some(mut project)) = (is_git, project)
                && project.is_git != is_git
            {
                project.is_git = is_git;
                hub.commit(vec![Event::Project { project }]);
            }
        });
    }

    pub(super) fn look_at_project_of(&self, agent: AgentId) {
        let thread = self.state.agents.get(&agent).map(|a| a.thread);
        if let Some(thread) = thread.and_then(|t| self.state.threads.get(&t)) {
            self.look_at_project(thread.project);
        }
    }

    // Threads -----------------------------------------------------------------------

    fn known_thread(&self, id: ThreadId) -> Result<(), Failure> {
        self.state
            .threads
            .contains_key(&id)
            .then_some(())
            .ok_or_else(|| not_found("thread"))
    }

    fn update_thread(
        &mut self,
        id: ThreadId,
        title: Option<String>,
        archived: Option<bool>,
        links: Option<Vec<Link>>,
    ) -> Outcome {
        self.known_thread(id)?;
        // Other devices will open these, so they are not taken as they come.
        let check = |l: Link| Link::new(&l.url, l.title);
        let links = links.map(|all| all.into_iter().map(check).collect::<Option<Vec<_>>>());
        if links == Some(None) {
            return Err(invalid("A link must be a web address."));
        }
        self.edit_thread(id, |t| {
            t.title = title
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(std::mem::take(&mut t.title));
            t.archived = archived.unwrap_or(t.archived);
            t.links = links.flatten().unwrap_or(std::mem::take(&mut t.links));
        });
        if archived == Some(true) {
            self.halt_watch(id);
        }
        Ok(Response::Done)
    }

    #[allow(clippy::too_many_arguments)]
    fn create_thread(
        &mut self,
        project: ProjectId,
        title: Option<String>,
        mode: Orchestration,
        prompt: String,
        images: Vec<String>,
        worktree: bool,
        reply: Answered,
    ) {
        let folder = match self.check_new_thread(project, &mode, &prompt) {
            Ok(folder) => folder,
            Err(e) => return drop(reply.send(Err(e))),
        };
        let now = Timestamp::now();
        let id = ThreadId::new();
        let title = title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| hush_harness::prompt::one_line(&prompt, 60));

        let mut names: Vec<String> = vec![];
        let mut agents: Vec<Agent> = mode
            .initial_agents()
            .into_iter()
            .map(|(role, spec)| {
                let seed = ItemId::new().as_uuid().as_u64_pair().1;
                let persona = Persona::generate(seed, names.iter().map(String::as_str));
                names.push(persona.name.clone());
                Agent {
                    id: AgentId::new(),
                    thread: id,
                    parent: None,
                    origin: AgentOrigin::Thread,
                    persona,
                    role,
                    task: None,
                    spec: spec.clone(),
                    // Until its folder is ready, so that messages wait.
                    status: AgentStatus::Starting,
                    activity: None,
                    machine: self.host.machine,
                    cwd: folder.clone(),
                    model_in_use: None,
                    session: None,
                    process: None,
                    context: None,
                    problem: None,
                    queued: vec![],
                    checkout: crate::git::checkout(Path::new(&folder)),
                    created_at: now,
                    updated_at: now,
                }
            })
            .collect();
        let thread = Thread {
            id,
            project,
            title,
            lead: agents[0].id,
            orchestration: mode.clone(),
            run: None,
            watch: None,
            links: vec![],
            page_shared: false,
            created_at: now,
            updated_at: now,
            archived: false,
        };

        // Lanes each get a worktree. Otherwise all agents of the thread share one.
        let lanes = matches!(mode, Orchestration::Lanes { .. });
        let trees: Vec<(Vec<AgentId>, PathBuf, String)> = if lanes {
            agents
                .iter()
                .map(|a| {
                    let (path, branch) = self.new_worktree(&thread.title, &a.persona.name, a.id);
                    (vec![a.id], path, branch)
                })
                .collect()
        } else if worktree {
            let (path, branch) = self.new_worktree(&thread.title, "", agents[0].id);
            vec![(agents.iter().map(|a| a.id).collect(), path, branch)]
        } else {
            vec![]
        };

        for (ids, path, branch) in &trees {
            for agent in agents.iter_mut().filter(|a| ids.contains(&a.id)) {
                agent.cwd = path.display().to_string();
                agent.checkout = Some(Checkout {
                    branch: Some(branch.clone()),
                    worktree: true,
                });
            }
        }

        let mut events = vec![Event::Thread { thread }];
        events.extend(agents.into_iter().map(|agent| Event::Agent { agent }));
        self.commit(events);

        let repo = PathBuf::from(folder);
        let make = async move {
            for (i, (_, path, branch)) in trees.iter().enumerate() {
                if let Err(e) = crate::git::add_worktree(&repo, path, branch).await {
                    for (_, path, branch) in &trees[..i] {
                        crate::git::remove_new_worktree(&repo, path, branch).await;
                    }
                    return Err(e);
                }
            }
            Ok(())
        };
        self.spawn(make, move |hub, made| {
            match made.map_err(|e| e.message).flatten() {
                Ok(()) => {
                    hub.folder_ready(id, prompt, images);
                    let _ = reply.send(Ok(Response::Thread { thread: id }));
                }
                Err(e) => {
                    hub.commit(vec![Event::ThreadDeleted { thread: id }]);
                    let message = format!("Could not create a worktree: {e}");
                    let _ = reply.send(Err(Failure::new(ErrorCode::Failed, message)));
                }
            }
        });
    }

    /// Start a new thread, unless the user has stopped it meanwhile. The request then waits
    /// for the user's next message.
    fn folder_ready(&mut self, thread: ThreadId, request: String, images: Vec<String>) {
        let mut members = self.members(thread);
        let Some(lead) = members.first().copied() else {
            return; // Deleted.
        };
        members.retain(|m| self.is_active(*m));
        if members.is_empty() {
            let message = Message::user(request, images);
            return self.edit_agent(lead, |a| a.queued.push(message));
        }
        for id in members {
            self.set_status(id, AgentStatus::Idle);
        }
        self.begin(thread, request, images);
    }

    /// Returns the project's folder.
    fn check_new_thread(
        &self,
        project: ProjectId,
        mode: &Orchestration,
        prompt: &str,
    ) -> Result<String, Failure> {
        let project = self.trusted(project)?;
        if prompt.trim().is_empty() {
            return Err(invalid("Write a message first."));
        }
        mode.validate().map_err(|e| invalid(e.to_string()))?;
        for (_, spec) in mode.initial_agents() {
            self.check_spec(spec)?;
        }
        if let Orchestration::Orchestrator { workers, .. } = mode {
            // What a worker may do depends on the lead, so that is checked when it starts.
            for worker in workers {
                self.usable_harness(worker.harness)?;
            }
        }
        Ok(project.path.clone())
    }

    /// The project, if agents may start there.
    pub(super) fn trusted(&self, id: ProjectId) -> Result<&Project, Failure> {
        let project = self.state.projects.get(&id);
        let project = project.ok_or_else(|| not_found("project"))?;
        if project.trusted {
            return Ok(project);
        }
        let why = format!(
            "Trust {} first. Its own hooks, skills and MCP servers can run commands as soon as an \
             agent starts there.",
            project.name
        );
        Err(Failure::new(ErrorCode::Conflict, why))
    }

    fn new_worktree(&self, title: &str, name: &str, id: AgentId) -> (PathBuf, String) {
        let id = id.to_string();
        // The end of a UUIDv7 is its random part.
        let unique = &id[id.len() - 6..];
        let words = crate::git::slug(&format!("{title} {name}"));
        let name = format!("{words}-{unique}");
        (
            self.host.data_dir.join("worktrees").join(&name),
            format!("hush/{name}"),
        )
    }

    pub(super) fn worktree_place(&self, id: AgentId) -> (PathBuf, String) {
        let agent = &self.state.agents[&id];
        self.new_worktree(
            agent.task.as_deref().unwrap_or("task"),
            &agent.persona.name,
            id,
        )
    }

    fn delete_thread(&mut self, id: ThreadId) -> Outcome {
        self.known_thread(id)?;
        let agents: Vec<AgentId> = self.state.thread_agents(id).map(|a| a.id).collect();
        for agent in agents {
            // Dropping the command channel ends the harness process.
            self.live.remove(&agent);
            self.config.held.retain(|(a, ..)| *a != agent);
            self.stop_jobs_of(agent);
            self.tokens.retain(|_, a| *a != agent);
            // Scratch files only. Worktrees may hold work, so they are never removed.
            let scratch = self.scratch_dir(agent);
            let session = self.ending.remove(&agent);
            let still_running = self.sessions.clone();
            self.tasks.spawn(async move {
                let _still_running = still_running;
                // It may write there until its very end.
                if let Some(session) = session {
                    let _ = tokio::time::timeout(Duration::from_secs(15), session).await;
                }
                let _ = tokio::fs::remove_dir_all(scratch).await;
            });
        }
        self.watches.update(&self.state.threads[&id], None);
        self.unprompted.remove(&id);
        self.commit(vec![Event::ThreadDeleted { thread: id }]);
        Ok(Response::Done)
    }

    fn stop_thread(&mut self, id: ThreadId) {
        let _ = self.pause_watch(id, true);
        self.edit_thread(id, |t| t.run = None);
        for agent in self.members(id) {
            self.edit_agent(agent, |a| a.queued.retain_mut(Message::keep_after_stop));
            self.interrupt(agent);
        }
    }

    fn open_thread(&mut self, conn: ConnId, thread: ThreadId) -> Outcome {
        self.known_thread(thread)?;
        // Read and subscribe in one step, so no item falls in between.
        let page = self.page(thread, None)?;
        if let Some(client) = self.clients.get_mut(&conn) {
            client.threads.insert(thread);
        }
        Ok(page)
    }

    fn page(&mut self, thread: ThreadId, before: Option<ItemId>) -> Outcome {
        self.known_thread(thread)?;
        // A byte of streamed text can take six bytes in a JSON string.
        let (items, complete) = self
            .store
            .transcript_page(thread, before, PAGE, hush_net::MAX_FRAME / 8)
            .map_err(|e| Failure::new(ErrorCode::Failed, e.to_string()))?;
        Ok(Response::Transcript {
            transcript: Transcript { items },
            complete,
        })
    }

    // Agents --------------------------------------------------------------------------

    /// hush shows a harness's own subagents, but cannot reach them.
    fn not_native(&self, id: AgentId) -> Result<(), Failure> {
        if self.agent(id)?.origin == AgentOrigin::Native {
            let why = "This subagent runs inside its parent's harness. Turn to the parent.";
            return Err(Failure::new(ErrorCode::Conflict, why));
        }
        Ok(())
    }

    fn message_item(&self, thread: ThreadId, id: ItemId) -> Result<Item, Failure> {
        let item = self
            .store
            .item(thread, id)
            .map_err(|e| Failure::new(ErrorCode::Failed, e.to_string()))?
            .ok_or_else(|| not_found("message"))?;
        if item.finished_message().is_none() {
            return Err(invalid("Choose a finished message."));
        }
        Ok(item)
    }

    fn send(
        &mut self,
        conn: ConnId,
        agent: AgentId,
        head: Option<ItemId>,
        text: String,
        images: Vec<ImageUpload>,
        reply: Answered,
    ) {
        if !images.is_empty()
            && let Err(e) = self.check_send(agent, head, &text, images.len())
        {
            return drop(reply.send(Err(e)));
        }
        self.with_images(conn, images, reply, move |hub, images, reply| {
            let _ = reply.send(hub.send_saved(agent, head, text, images));
        });
    }

    pub(super) fn check_send(
        &self,
        id: AgentId,
        head: Option<ItemId>,
        text: &str,
        images: usize,
    ) -> Result<ThreadId, Failure> {
        self.not_native(id)?;
        if text.trim().is_empty() && images == 0 {
            return Err(invalid("Write a message first."));
        }
        let agent = self.agent(id)?;
        self.check_spec(&agent.spec)?;
        self.trusted(self.state.threads[&agent.thread].project)?;
        let thread = agent.thread;
        if let Some(head) = head
            && self.message_item(thread, head)?.reply_to.is_some()
        {
            return Err(invalid("Reply to the original message."));
        }
        Ok(thread)
    }

    fn send_saved(
        &mut self,
        id: AgentId,
        head: Option<ItemId>,
        text: String,
        images: Vec<String>,
    ) -> Outcome {
        // Much can have changed while images were written.
        let thread = self.check_send(id, head, &text, images.len())?;
        let t = &self.state.threads[&thread];
        // Talking to the first agent of a finished pipeline or review loop runs it again.
        let steps = matches!(
            t.orchestration,
            Orchestration::Pipeline { .. } | Orchestration::ReviewLoop { .. }
        );
        if head.is_none() && steps && t.run.is_none() && id == t.lead {
            self.begin(thread, text, images);
        } else {
            let mut message = Message::user(text, images);
            message.reply_to = head;
            self.deliver(id, message);
        }
        self.edit_thread(thread, |t| t.archived = false);
        Ok(Response::Done)
    }

    fn remove_queued(&mut self, id: AgentId, message: MessageId) -> Outcome {
        let agent = self.agent(id)?;
        let Some(found) = agent.queued.iter().find(|m| m.id == message) else {
            let why = "That message is no longer waiting, so it is too late to remove it.";
            return Err(Failure::new(ErrorCode::Conflict, why));
        };
        if found.user_text().is_none() {
            let why = "Only messages you wrote can be removed.";
            return Err(Failure::new(ErrorCode::Forbidden, why));
        }
        let (thread, step) = (agent.thread, found.starts_run());
        self.edit_agent(id, |a| a.queued.retain(|m| m.id != message));
        if step {
            // It was the start of a pipeline or review loop, which now has nothing to do.
            self.edit_thread(thread, |t| t.run = None);
        }
        Ok(Response::Done)
    }

    fn answer_request(&mut self, id: RequestId, answer: Answer) -> Outcome {
        if self.jobs.asked.contains_key(&id) {
            return self.answer_job(id, answer);
        }
        let request = self.state.requests.get(&id).ok_or_else(|| {
            Failure::new(
                ErrorCode::NotFound,
                "That request has already been answered.",
            )
        })?;
        let fits = match (&request.body, &answer) {
            (
                RequestBody::Approval {
                    always: offered, ..
                },
                Answer::Allow { always },
            ) => offered.is_some() || !always,
            (RequestBody::Approval { .. }, Answer::Deny { .. } | Answer::Dismiss) => true,
            (RequestBody::Question { .. }, Answer::Answers { .. } | Answer::Dismiss) => true,
            _ => false,
        };
        if !fits {
            return Err(invalid("That answer does not fit the request."));
        }
        let (item, allowed) = (request.item, matches!(answer, Answer::Allow { .. }));
        let found = self
            .live
            .values()
            .find_map(|l| Some((l.request_key(id)?.to_string(), l.commands.clone()?)));
        let sent = found.is_some_and(|(request, commands)| {
            commands
                .try_send(Command::Answer { request, answer })
                .is_ok()
        });
        if let Some(item) = item.filter(|_| sent) {
            self.call_answered(item, allowed);
        }
        self.close_request(id);
        if sent {
            Ok(Response::Done)
        } else {
            Err(Failure::new(
                ErrorCode::Conflict,
                "The agent is no longer waiting for this.",
            ))
        }
    }

    fn set_agent(
        &mut self,
        id: AgentId,
        model: Setting<String>,
        effort: Setting<hush_core::harness::Effort>,
        permission: Option<hush_core::harness::Permission>,
    ) -> Outcome {
        let mut spec = self.agent(id)?.spec.clone();
        let before = spec.permission;
        spec.model = model.apply(spec.model).filter(|m| !m.is_empty());
        spec.effort = effort.apply(spec.effort);
        spec.permission = permission.unwrap_or(spec.permission);
        self.check_spec(&spec)?;
        if spec.permission != before && self.is_active(id) {
            return Err(Failure::new(
                ErrorCode::Conflict,
                "Permissions can change once this turn ends.",
            ));
        }
        if spec.permission != before {
            // Permissions are fixed when a harness starts. The next prompt resumes it.
            self.close_session(id);
        } else if !self.tell_choice(id, choice(&spec)) {
            let why = "The agent takes no changes at the moment. Stop it or try again.";
            return Err(Failure::new(ErrorCode::Failed, why));
        }
        self.edit_agent(id, |a| a.spec = spec);
        Ok(Response::Done)
    }

    fn rename_agent(&mut self, id: AgentId, name: String, seed: Option<u64>) -> Outcome {
        let thread = self.agent(id)?.thread;
        let name = name.trim().to_string();
        if name.is_empty() || name.chars().count() > 40 {
            return Err(invalid("A name has 1 to 40 characters."));
        }
        // Agents address each other by name.
        let taken = self
            .state
            .thread_agents(thread)
            .any(|a| a.id != id && a.persona.name.eq_ignore_ascii_case(&name));
        if taken {
            return Err(invalid(format!(
                "Another agent in this thread is called {name}."
            )));
        }
        self.edit_agent(id, |a| {
            a.persona.name = name;
            a.persona.avatar_seed = seed.unwrap_or(a.persona.avatar_seed);
        });
        Ok(Response::Done)
    }

    /// Write images to files, which is how harnesses take them, then go on with their paths.
    fn with_images(
        &mut self,
        conn: ConnId,
        images: Vec<ImageUpload>,
        reply: Answered,
        then: impl FnOnce(&mut Hub, Vec<String>, Answered) + Send + 'static,
    ) {
        if images.is_empty() {
            return then(self, vec![], reply);
        }
        self.saving.insert(conn, vec![]);
        let dir = self.host.data_dir.join("images");
        self.spawn_blocking(
            move || save_images(&dir, images),
            move |hub, saved| {
                let later = hub.saving.remove(&conn).unwrap_or_default();
                match saved.flatten() {
                    Ok(paths) => then(hub, paths, reply),
                    Err(e) => drop(reply.send(Err(e))),
                }
                for (caller, request, reply) in later {
                    hub.call(conn, caller, request, reply);
                }
            },
        );
    }
}

fn save_images(dir: &Path, images: Vec<ImageUpload>) -> Result<Vec<String>, Failure> {
    let failed = |e: std::io::Error| {
        Failure::new(ErrorCode::Failed, format!("Could not save the image: {e}"))
    };
    let mut paths = Vec::with_capacity(images.len());
    for image in images {
        let extension = match image.mime.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            other => return Err(invalid(format!("{other} images are not supported."))),
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&image.base64)
            .map_err(|_| invalid("The image is damaged."))?;
        std::fs::create_dir_all(dir).map_err(failed)?;
        let path = dir.join(format!("{}.{extension}", ItemId::new()));
        std::fs::write(&path, bytes).map_err(failed)?;
        paths.push(path.display().to_string());
    }
    Ok(paths)
}

fn expand(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

fn list_folders(path: Option<String>) -> Outcome {
    let dir = expand(path.as_deref().unwrap_or("~"));
    let entries =
        std::fs::read_dir(&dir).map_err(|e| invalid(format!("{}: {e}", dir.display())))?;
    let mut folders: Vec<Folder> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let path = e.path();
            (!name.starts_with('.')).then(|| Folder {
                is_git: path.join(".git").exists(),
                path: path.display().to_string(),
                name,
            })
        })
        .collect();
    folders.sort_by_key(|f| f.name.to_lowercase());
    Ok(Response::Folders {
        parent: dir.parent().map(|p| p.display().to_string()),
        path: dir.display().to_string(),
        folders,
    })
}
