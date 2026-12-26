use super::{Hub, client_requests::not_found};
use hush_core::{ids::*, project::Thread};
use hush_protocol::{EditPage, ErrorCode, Failure, Response, page::Page};
use serde_json::json;

const READ_BYTES: usize = 8 << 10;

impl Hub {
    pub(super) fn set_page_sharing(
        &mut self,
        id: ThreadId,
        enabled: bool,
    ) -> Result<Response, Failure> {
        let thread = self
            .state
            .threads
            .get(&id)
            .ok_or_else(|| not_found("thread"))?;
        if enabled && !self.can_share_page(thread) {
            return Err(Failure::new(
                ErrorCode::Conflict,
                "Choose an active thread in a trusted project.",
            ));
        }
        self.edit_thread(id, |t| t.page_shared = enabled);
        Ok(Response::Done)
    }

    fn can_share_page(&self, thread: &Thread) -> bool {
        !thread.archived
            && self
                .state
                .projects
                .get(&thread.project)
                .is_some_and(|p| p.trusted && !p.archived)
    }

    fn shared_page(&self, caller: AgentId) -> Result<(ThreadId, Page), String> {
        let id = self.state.agents[&caller].thread;
        let thread = self.state.threads.get(&id);
        if !thread.is_some_and(|t| t.page_shared && self.can_share_page(t)) {
            return Err("This Page isn't shared. Only the user can enable sharing.".into());
        }
        let page = self
            .store
            .read_page(id, None)
            .map_err(|_| "Could not read the Page.")?;
        Ok((id, page))
    }

    pub(super) fn read_shared_page(
        &self,
        caller: AgentId,
        offset: usize,
    ) -> Result<String, String> {
        let (_, page) = self.shared_page(caller)?;
        let rest = page
            .markdown
            .get(offset..)
            .ok_or("Use a valid UTF-8 byte offset from read_page.")?;
        let end = rest.floor_char_boundary(READ_BYTES);
        Ok(json!({
            "revision": page.revision,
            "offset": offset,
            "markdown": &rest[..end],
            "next_offset": (end < rest.len()).then_some(offset + end),
        })
        .to_string())
    }

    pub(super) fn edit_shared_page(
        &mut self,
        caller: AgentId,
        edit: EditPage,
    ) -> Result<String, String> {
        let (thread, page) = self.shared_page(caller)?;
        if page.revision != edit.base {
            return Err("The Page changed. Call read_page again before editing.".into());
        }
        let mut markdown = page.markdown;
        if edit.passage == edit.replacement {
            return Err("That edit would not change the Page.".into());
        }
        if edit.passage.is_empty() {
            markdown.push_str(&edit.replacement);
        } else {
            let start = markdown
                .find(&edit.passage)
                .ok_or("No exact match. Check the text with read_page.")?;
            if markdown.rfind(&edit.passage) != Some(start) {
                return Err("More than one match. Include more surrounding text.".into());
            }
            markdown.replace_range(start..start + edit.passage.len(), &edit.replacement);
        }
        let saved = self
            .save_page(thread, edit.base, markdown, Some(caller), None)
            .map_err(|e| match e.code {
                ErrorCode::Invalid | ErrorCode::Outdated => e.message,
                _ => "Could not save the Page.".into(),
            })?;
        Ok(json!({"revision": saved.revision}).to_string())
    }
}
