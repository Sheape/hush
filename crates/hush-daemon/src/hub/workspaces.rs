use super::{Answered, Hub, client_requests::not_found};
use hush_core::{
    event::Event,
    ids::ProjectId,
    project::{Project, WorkspaceKind},
};
use hush_protocol::{ErrorCode, Failure, Response};
use std::{
    ffi::CString,
    fs::{DirBuilder, OpenOptions},
    io,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::Path,
};

impl Hub {
    fn check_workspace_path(&self, path: &Path) -> Result<(), Failure> {
        if self
            .state
            .projects
            .values()
            .any(|p| path.starts_with(&p.path))
        {
            return Err(Failure::new(
                ErrorCode::Conflict,
                "Keep the daemon’s data folder outside your projects.",
            ));
        }
        Ok(())
    }

    pub(super) fn create_workspace(&self, kind: WorkspaceKind, name: String, reply: Answered) {
        let data = self.host.data_dir.clone();
        if let Err(error) = self.check_workspace_path(&data.join("workspaces")) {
            return drop(reply.send(Err(error)));
        }
        let make = move || {
            let id = ProjectId::new();
            DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(&data)
                .map_err(failed)?;
            let root = data.canonicalize().map_err(failed)?.join("workspaces");
            let path = root.join(id.to_string());
            let path = path.to_str().ok_or_else(|| {
                Failure::new(ErrorCode::Failed, "The workspace path is not valid UTF-8.")
            })?;
            let project = Project::new_workspace(id, path.into(), kind, &name)
                .map_err(|why| Failure::new(ErrorCode::Invalid, why))?;
            make_folder(&root, id).map_err(failed)?;
            Ok(project)
        };
        self.spawn_blocking(make, move |hub, made| {
            let result = made.flatten().and_then(|project| {
                hub.check_workspace_path(Path::new(&project.path))?;
                let id = project.id;
                hub.commit(vec![Event::Project { project }]);
                Ok(Response::Project { project: id })
            });
            let _ = reply.send(result);
        });
    }

    pub(super) fn set_workspace(
        &mut self,
        id: ProjectId,
        kind: Option<WorkspaceKind>,
    ) -> Result<Response, Failure> {
        let mut project = self
            .state
            .projects
            .get(&id)
            .cloned()
            .ok_or_else(|| not_found("project"))?;
        project
            .set_workspace(kind)
            .map_err(|why| Failure::new(ErrorCode::Conflict, why))?;
        self.commit(vec![Event::Project { project }]);
        Ok(Response::Done)
    }
}

fn failed(error: io::Error) -> Failure {
    Failure::new(
        ErrorCode::Failed,
        format!("Could not create a workspace: {error}"),
    )
}

fn make_folder(root: &Path, id: ProjectId) -> io::Result<()> {
    if let Err(e) = DirBuilder::new().mode(0o700).create(root)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    let opened = dir.metadata()?;
    if opened.mode() & 0o077 != 0 {
        return Err(io::Error::other("The workspaces folder must be private."));
    }
    for ancestor in root.ancestors() {
        if ancestor.join(".git").try_exists()? {
            return Err(io::Error::other(
                "Keep the daemon’s data folder outside git repositories.",
            ));
        }
    }
    // Use the open directory, not its path: a replacement symlink cannot redirect mkdir.
    let name = CString::new(id.to_string()).expect("UUIDs contain no nulls");
    if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let current = root.symlink_metadata()?;
    if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
        return Err(io::Error::other(
            "The workspaces folder changed. Try again.",
        ));
    }
    Ok(())
}
