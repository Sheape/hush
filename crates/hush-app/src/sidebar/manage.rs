//! Renaming, archiving and deleting threads and projects.

use crate::{
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    theme::ActiveHush as _,
    toast,
    ui::{Answers as _, ForFingers as _, fmt, menu_item, status::ThreadStatus},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::{DialogClose, DialogFooter},
        input::{Input, InputState},
        menu::PopupMenu,
        notification::Notification,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::ids::{ProjectId, ThreadId};
use hush_protocol::Request;
use std::{cell::Cell, rc::Rc};

/// Folders named in the question before deleting; more are counted.
const FOLDERS_SHOWN: usize = 4;

pub fn thread_menu(
    menu: PopupMenu,
    id: ThreadId,
    title: SharedString,
    archived: bool,
    cx: &App,
) -> PopupMenu {
    let (archive, icon) = match archived {
        true => ("Restore", IconName::ArchiveRestore),
        false => ("Archive", IconName::Archive),
    };
    menu.min_w(px(160.))
        .item(
            menu_item("Rename", cx)
                .icon(IconName::Pencil)
                .on_click(move |_, window, cx| rename_thread(id, title.clone(), window, cx)),
        )
        .item(
            menu_item(archive, cx)
                .icon(icon)
                .on_click(move |_, _, cx| archive_thread(id, !archived, cx)),
        )
        .separator()
        .item(
            menu_item("Delete", cx)
                .icon(IconName::Trash)
                .danger()
                .on_click(move |_, window, cx| delete_thread(id, window, cx)),
        )
}

pub fn project_menu(
    menu: PopupMenu,
    id: ProjectId,
    name: SharedString,
    archived: bool,
    cx: &App,
) -> PopupMenu {
    let (archive, icon) = match archived {
        true => ("Restore project", IconName::ArchiveRestore),
        false => ("Archive project", IconName::Archive),
    };
    menu.min_w(px(180.))
        .when(!archived, |menu| {
            menu.item(
                menu_item("New thread", cx)
                    .icon(IconName::SquarePen)
                    .on_click(move |_, _, cx| nav::go(Route::NewThreadIn(id), cx)),
            )
        })
        .item(
            menu_item("Rename", cx)
                .icon(IconName::Pencil)
                .on_click(move |_, window, cx| rename_project(id, name.clone(), window, cx)),
        )
        .item(
            menu_item(archive, cx)
                .icon(icon)
                .on_click(move |_, _, cx| archive_project(id, !archived, cx)),
        )
}

/// Send to the daemon that has it, or say why that is not possible now.
fn tell(whose: Option<(DaemonId, bool)>, request: Request, cx: &mut App) -> bool {
    match whose {
        Some((daemon, true)) => {
            cx.send(daemon, request);
            true
        }
        Some((_, false)) => {
            toast::failed("Its machine is offline. Try again when it is back.", cx);
            false
        }
        None => false,
    }
}

fn tell_thread(id: ThreadId, request: Request, cx: &mut App) -> bool {
    let whose = cx.fleet().thread(id).map(|t| (t.daemon, t.online));
    tell(whose, request, cx)
}

fn tell_project(id: ProjectId, request: Request, cx: &mut App) -> bool {
    let whose = cx.fleet().project(id).map(|p| (p.daemon, p.online));
    tell(whose, request, cx)
}

pub fn rename_thread(id: ThreadId, title: SharedString, window: &mut Window, cx: &mut App) {
    let save = move |title, cx: &mut App| {
        let request = Request::UpdateThread {
            thread: id,
            title: Some(title),
            archived: None,
            links: None,
        };
        tell_thread(id, request, cx);
    };
    ask_name("Rename thread", title, save, window, cx);
}

fn rename_project(id: ProjectId, name: SharedString, window: &mut Window, cx: &mut App) {
    let save = move |name, cx: &mut App| {
        let request = Request::UpdateProject {
            project: id,
            name: Some(name),
            trusted: None,
            archived: None,
        };
        tell_project(id, request, cx);
    };
    ask_name("Rename project", name, save, window, cx);
}

/// Ask for another name. Enter saves it, Escape does not.
fn ask_name(
    title: &'static str,
    name: SharedString,
    save: impl Fn(String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let field = cx.new(|cx| InputState::new(window, cx).default_value(name));
    let save = {
        let field = field.clone();
        Rc::new(move |cx: &mut App| {
            let name = field.read(cx).value().trim().to_string();
            let given = !name.is_empty();
            if given {
                save(name, cx);
            }
            given
        })
    };
    let unfocused = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if unfocused.replace(false) {
            field.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            });
        }
        let (enter, click) = (save.clone(), save.clone());
        dialog
            .w(px(400.))
            .title(title)
            .child(Input::new(&field).aria_label(title))
            .on_ok(move |_, _, cx| enter(cx))
            .footer(
                DialogFooter::new().child(cancel()).child(
                    Button::new("save-name")
                        .for_fingers(cx)
                        .primary()
                        .label("Rename")
                        .on_click(move |_, window, cx| {
                            if click(cx) {
                                window.close_dialog(cx);
                            }
                        }),
                ),
            )
    });
}

/// The kit's own button takes all the width it can get.
fn cancel() -> Div {
    div().child(DialogClose::new().trigger(|button| button.label("Cancel")))
}

pub fn archive_thread(id: ThreadId, archived: bool, cx: &mut App) {
    set_archived(id, archived, cx);
    let working = ThreadStatus::of(&cx.fleet(), id).is_active();
    let message = match (archived, working) {
        (true, true) => "Thread archived. Its agents go on working.",
        (true, false) => "Thread archived",
        (false, _) => "Thread restored",
    };
    let online = cx.fleet().thread(id).is_some_and(|t| t.online);
    if online {
        undo(
            message,
            move |cx| {
                set_archived(id, !archived, cx);
            },
            cx,
        );
    }
}

fn set_archived(id: ThreadId, archived: bool, cx: &mut App) {
    let request = Request::UpdateThread {
        thread: id,
        title: None,
        archived: Some(archived),
        links: None,
    };
    tell_thread(id, request, cx);
}

fn archive_project(id: ProjectId, archived: bool, cx: &mut App) {
    let set = move |archived, cx: &mut App| {
        let request = Request::UpdateProject {
            project: id,
            name: None,
            trusted: None,
            archived: Some(archived),
        };
        tell_project(id, request, cx)
    };
    if set(archived, cx) {
        let message = match archived {
            true => "Project archived. Its folder stays as it is.",
            false => "Project restored",
        };
        undo(
            message,
            move |cx| {
                set(!archived, cx);
            },
            cx,
        );
    }
}

fn undo(message: &'static str, undo: impl Fn(&mut App) + 'static, cx: &mut App) {
    let undo = Rc::new(undo);
    let toast = Notification::success(message)
        .action(move |_, _, cx| {
            let undo = undo.clone();
            Button::new("undo")
                .for_fingers(cx)
                .label("Undo")
                .on_click(cx.listener(move |toast, _, window, cx| {
                    undo(cx);
                    toast.dismiss(window, cx);
                }))
        })
        .autohide(true);
    toast::show(toast, cx);
}

/// Ask, and say what goes and what stays, then delete.
pub fn delete_thread(id: ThreadId, window: &mut Window, cx: &mut App) {
    let (title, busy, mut folders) = {
        let fleet = cx.fleet();
        let Some(thread) = fleet.thread(id) else {
            return;
        };
        let worktrees = fleet
            .thread_agents(id)
            .filter(|a| a.checkout.as_ref().is_some_and(|c| c.worktree))
            .map(|a| SharedString::from(a.cwd.clone()));
        let folders: Vec<SharedString> = worktrees.collect();
        let status = ThreadStatus::of(&fleet, id);
        (
            thread.title.clone(),
            status.working + status.waiting,
            folders,
        )
    };
    folders.sort();
    folders.dedup();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let line = |text: String| div().child(text);
        let faint = cx.hush().faint;
        let stays = match folders.len() {
            0 => "Files that agents changed stay as they are, and what they cost stays in Usage.",
            _ => {
                "Files that agents changed stay as they are, and what they cost stays in Usage. \
                 These worktrees stay on disk too:"
            }
        };
        let left_out = folders.len().saturating_sub(FOLDERS_SHOWN);
        alert
            .title("Delete this thread?")
            .child(
                v_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(line(format!(
                        "“{title}” and all its messages will be gone for good."
                    )))
                    .when(busy > 0, |this| {
                        this.child(line(format!(
                            "{} still at work here will be stopped.",
                            fmt::plural(busy, "agent")
                        )))
                    })
                    .child(line(stays.into()))
                    .when(!folders.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .id("worktrees")
                                .test_support()
                                .gap(px(2.))
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .children(folders.iter().take(FOLDERS_SHOWN).cloned())
                                .when(left_out > 0, |this| {
                                    this.child(
                                        div()
                                            .text_color(faint)
                                            .child(format!("and {left_out} more")),
                                    )
                                }),
                        )
                    }),
            )
            .answers("Cancel", "Delete thread", ButtonVariant::Danger, cx)
            .on_ok(move |_, _, cx| {
                let gone = tell_thread(id, Request::DeleteThread { thread: id }, cx);
                if gone && nav::current(cx) == Route::Thread(id) {
                    nav::replace(nav::home(cx), cx);
                }
                true
            })
    });
}
