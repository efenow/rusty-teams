use std::path::{Path, PathBuf};

use app_base::format::Zone;
use app_ui_kit::render::render_blocks;
use chrono::Utc;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use teams_core::education::{
    EduResource, SubmissionStatus, WorkItem, WorkLabel, WorkState, missing_files, work_state,
};

use super::labels::{
    block_text, close_text, due_text, file_kind, notice_text, points_text, problem_text,
    status_text, turn_in_text, upload_problem_text,
};
use super::{
    AssignmentsPage, HEADER_HEIGHT, PAGE_PADDING, Section, banner, centered, has_pictures,
    icon_button, refresh_button, saved_time, tag, text_blocks,
};
use crate::education::{UploadState, WorkAction, WorkNotice, WorkProgress, WorkUpload};
use crate::i18n::{tr, tr_with};
use crate::theme;
use app_composer::views::attachment_tray::read_attachment;
use app_ui_kit::file_badge::file_badge;
use app_ui_kit::scroll_edge::with_top_edge;
use app_ui_kit::widgets::symbol;

pub const TURN_IN_TAG: &str = "shell/islands/main/assignment-bar";
const DETAIL_DIVIDER: &str = "shell/islands/main/assignment/divider-scroll";
/// Text wider than this is hard to read on a wide window.
const TEXT_WIDTH: f32 = 760.;
/// From here on, a second column stands beside the work.
const TWO_COLUMNS_FROM: f32 = 1040.;
const SIDE_WIDTH: f32 = 340.;
/// Below this the state moves from the top bar into the page.
const STATE_IN_BAR_FROM: f32 = 820.;
const FILE_BADGE_SIZE: f32 = 26.;
const FILE_ROW_HEIGHT: f32 = 40.;

fn read_work_file(path: &Path) -> Result<Vec<u8>, String> {
    read_attachment(path).map(|file| file.bytes)
}

/// The address to attach: `https://` is added when the student left it out.
fn link_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    let full = if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    };
    let address = app_base::open_link::openable_url(&full)?;
    let rest = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"))?;
    let named = rest.split('/').next()?.contains('.');
    named.then_some(address)
}

fn heading(text: String) -> Div {
    div()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_soft())
        .child(text)
}

fn section(title: String) -> Div {
    v_flex().gap(px(8.)).child(heading(title))
}

fn column() -> Div {
    v_flex().w_full().gap(px(20.))
}

fn quiet(text: String) -> Div {
    div()
        .text_size(px(13.))
        .text_color(theme::text_soft())
        .child(text)
}

/// The running change, else the state the server gave.
fn current_state(item: &WorkItem, progress: &WorkProgress) -> (String, Hsla) {
    let running = |key: &str| (tr(key), theme::text_muted());
    match progress.action {
        Some(WorkAction::TurningIn) => running("education.turning_in"),
        Some(WorkAction::Undoing) => running("education.undoing"),
        Some(WorkAction::AddingLink) => running("education.adding_link"),
        None if matches!(progress.notice, Some(WorkNotice::Unchecked(_))) => {
            (tr("education.state_unknown"), theme::amber())
        }
        None => status_text(item, Utc::now(), Zone::Local),
    }
}

fn file_row(id: String) -> Stateful<Div> {
    h_flex()
        .id(SharedString::from(id))
        .min_h(px(FILE_ROW_HEIGHT))
        .px(px(12.))
        .gap(px(10.))
        .items_center()
        .rounded(px(8.))
        .bg(theme::surface_raised())
        .text_size(px(13.5))
}

impl AssignmentsPage {
    pub(super) fn on_link_input(
        &mut self,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.link_invalid = false;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.confirm_link(cx),
            _ => {}
        }
    }

    pub(super) fn close_link_form(&mut self, cx: &mut Context<Self>) {
        self.adding_link = false;
        self.link_invalid = false;
        cx.notify();
    }

    fn open_link_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding_link = true;
        for input in [&self.link_url, &self.link_name] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.link_url
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn confirm_link(&mut self, cx: &mut Context<Self>) {
        let Some(url) = link_address(&self.link_url.read(cx).value()) else {
            self.link_invalid = true;
            return cx.notify();
        };
        let name = self.link_name.read(cx).value().trim().to_owned();
        let name = if name.is_empty() { url.clone() } else { name };
        let mut started = false;
        self.with_open(cx, |state, id, cx| {
            started = state.add_work_link(id, name, url, cx);
        });
        // While something else runs the address stays in the form.
        if started {
            self.close_link_form(cx);
        }
    }

    fn with_open(
        &mut self,
        cx: &mut Context<Self>,
        act: impl FnOnce(
            &mut crate::app_state::AppState,
            &str,
            &mut Context<crate::app_state::AppState>,
        ),
    ) {
        self.app.update(cx, |state, cx| {
            if let Some((_, id)) = state.education.open.clone() {
                act(state, &id, cx);
            }
        });
    }

    fn add_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.with_open(cx, |state, id, cx| {
            state.add_work_files(id, paths, read_work_file, cx)
        });
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let Some((_, assignment_id)) = self.app.read(cx).education.open.clone() else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        let app = self.app.downgrade();
        cx.spawn(async move |_, cx| {
            // The files belong to the assignment the button was on, whatever is open now.
            if let Ok(Ok(Some(paths))) = picked.await {
                app.update(cx, |state, cx| {
                    state.add_work_files(&assignment_id, paths, read_work_file, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// Back on the left; state and the one thing to do next on the right.
    fn top_bar(
        &self,
        item: Option<(&WorkItem, WorkState, &WorkProgress, bool)>,
        state_in_bar: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let education = &self.app.read(cx).education;
        let loading = education.open_loading;
        let in_teams = education
            .open_item()
            .is_some_and(|item| item.assignment.web_url.is_some());
        let state = item
            .filter(|_| state_in_bar)
            .map(|(item, _, progress, _)| current_state(item, progress));
        h_flex()
            .debug_selector(|| TURN_IN_TAG.into())
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .px(px(PAGE_PADDING - 6.))
            .gap(px(8.))
            .items_center()
            .child(
                Button::new("assignment-back")
                    .ghost()
                    .icon(symbol("arrow_back", 16., theme::text_soft()))
                    .label(tr("education.back"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app.update(cx, |state, cx| {
                            state.close_assignment(cx);
                            state.refresh_class_work(cx);
                        });
                        this.close_link_form(cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .children(state.map(|(text, color)| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(color)
                            .child(text)
                    })),
            )
            .when(in_teams, |header| {
                header.child(
                    icon_button(
                        "assignment-in-teams",
                        "open_in_new",
                        theme::text_soft(),
                        tr("education.open_in_teams"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app
                            .update(cx, |state, cx| state.open_work_in_teams(cx))
                    })),
                )
            })
            .child(refresh_button(loading, cx))
            .children(
                item.and_then(|(item, state, _, may_edit)| {
                    self.main_button(item, state, may_edit, cx)
                }),
            )
    }

    fn main_button(
        &self,
        item: &WorkItem,
        state: WorkState,
        may_edit: bool,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        if let Some(kind) = state.turn_in {
            let group = item.submission.as_ref().is_some_and(|own| own.group);
            let education = &self.app.read(cx).education;
            let blocked = education.turn_in_block(&item.assignment.id).is_some();
            return Some(
                Button::new("work-turn-in")
                    .label(turn_in_text(kind, group))
                    .primary()
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_open(cx, |state, id, cx| state.turn_in_work(id, cx))
                    })),
            );
        }
        state.can_undo.then(|| {
            Button::new("work-undo")
                .label(tr("education.undo"))
                .disabled(!may_edit)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.with_open(cx, |state, id, cx| state.undo_turn_in(id, cx))
                }))
        })
    }

    /// `removable` is set for the student's own work, and says whether it can go right now.
    fn resource_row(
        &self,
        prefix: &str,
        resource: &EduResource,
        removable: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let opened = resource.clone();
        let kind = file_kind(resource.kind, &resource.name);
        let mark = match kind {
            Some(kind) => file_badge(kind, FILE_BADGE_SIZE),
            None => {
                let name = if resource.link.is_some() {
                    "link"
                } else {
                    "open_in_new"
                };
                div()
                    .size(px(FILE_BADGE_SIZE))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(symbol(name, 18., theme::accent_text()))
            }
        };
        let app = self.app.clone();
        let menu_resource = resource.clone();
        let menu = Button::new(SharedString::from(format!("{prefix}-menu-{}", resource.id)))
            .ghost()
            .icon(symbol("more_horiz", 18., theme::text_soft()))
            .tooltip(tr("education.file_menu"))
            .dropdown_menu(move |menu, _, _| {
                let (open_app, open_resource) = (app.clone(), menu_resource.clone());
                let mut menu = menu.item(PopupMenuItem::new(tr("education.open_online")).on_click(
                    move |_, _, cx| {
                        open_app
                            .update(cx, |state, cx| state.open_work_resource(&open_resource, cx))
                    },
                ));
                if menu_resource.file_url.is_some() {
                    let (app, resource) = (app.clone(), menu_resource.clone());
                    menu = menu.item(PopupMenuItem::new(tr("education.download")).on_click(
                        move |_, _, cx| {
                            app.update(cx, |state, cx| state.download_work_resource(&resource, cx))
                        },
                    ));
                }
                if let Some(enabled) = removable {
                    let (app, id) = (app.clone(), menu_resource.id.clone());
                    menu = menu.item(
                        PopupMenuItem::new(tr("common.remove"))
                            .disabled(!enabled)
                            .on_click(move |_, _, cx| {
                                app.update(cx, |state, cx| {
                                    if let Some((_, work)) = state.education.open.clone() {
                                        state.remove_work(&work, &id, cx);
                                    }
                                })
                            }),
                    );
                }
                menu
            });
        file_row(format!("{prefix}-{}", resource.id))
            .cursor_pointer()
            .when(resource.link.is_some(), |row| row.py(px(8.)))
            .hover(|row| row.bg(theme::row_hover()))
            .child(mark)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(resource.name.clone()))
                    // A name can say anything, so the address shows too.
                    .children(resource.link.clone().map(|link| {
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(theme::text_muted())
                            .child(link)
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.app
                    .update(cx, |state, cx| state.open_work_resource(&opened, cx))
            }))
            // The menu must not open the file under it.
            .child(
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(menu),
            )
    }

    fn upload_row(&self, upload: &WorkUpload, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = upload.id;
        let (text, failed) = match &upload.state {
            UploadState::Waiting => (tr("education.upload_waiting"), false),
            UploadState::Running(percent) => (
                tr_with(
                    "education.upload_running",
                    &[("percent", &percent.to_string())],
                ),
                false,
            ),
            UploadState::Failed(problem) => (upload_problem_text(problem), true),
        };
        let color = if failed {
            theme::red_soft()
        } else {
            theme::text_muted()
        };
        let mark = if failed { "error" } else { "upload" };
        file_row(format!("upload-{id}"))
            .py(px(8.))
            .child(symbol(mark, 18., color).flex_none())
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(upload.name.clone()))
                    .child(div().text_size(px(12.)).text_color(color).child(text)),
            )
            .when(failed, |row| {
                row.child(
                    Button::new(SharedString::from(format!("retry-upload-{id}")))
                        .label(tr("common.retry"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_open(cx, |state, work, cx| {
                                state.retry_work_upload(work, id, read_work_file, cx)
                            })
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("drop-upload-{id}")))
                        .label(tr("common.remove"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_open(cx, |state, work, cx| {
                                state.drop_work_upload(work, id, cx)
                            })
                        })),
                )
            })
    }

    fn link_form(&self, cx: &mut Context<Self>) -> Div {
        v_flex()
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(theme::surface_raised())
            .child(Input::new(&self.link_url))
            .child(Input::new(&self.link_name))
            .when(self.link_invalid, |form| {
                form.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::red_soft())
                        .child(tr("education.link_invalid")),
                )
            })
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("work-link-cancel")
                            .label(tr("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_link_form(cx))),
                    )
                    .child(
                        Button::new("work-link-add")
                            .label(tr("common.add"))
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_link(cx))),
                    ),
            )
    }

    fn own_work(
        &self,
        item: &WorkItem,
        state: WorkState,
        progress: &WorkProgress,
        may_edit: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        // After a turn-in only the files count that the server lists as turned in.
        let submitted = item
            .submission
            .as_ref()
            .is_some_and(|own| own.status == SubmissionStatus::Submitted);
        let resources = item.submission.as_ref().map_or(&[][..], |own| {
            if submitted {
                &own.submitted_resources
            } else {
                &own.resources
            }
        });
        let empty = resources.is_empty() && progress.uploads.is_empty();
        let rows: Vec<Stateful<Div>> = resources
            .iter()
            .map(|resource| {
                let removing = progress.removing.contains(&resource.id);
                let removable = state.can_edit.then_some(may_edit && !removing);
                self.resource_row("work", resource, removable, cx)
                    .when(removing, |row| row.opacity(0.5))
            })
            .collect();
        let uploads: Vec<Stateful<Div>> = progress
            .uploads
            .iter()
            .map(|upload| self.upload_row(upload, cx))
            .collect();
        section(tr("education.my_work"))
            .children(rows)
            .children(uploads)
            .when(empty, |work| {
                work.child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme::text_muted())
                        .child(match item.submission {
                            Some(_) => tr("education.no_work"),
                            None => tr("education.state_unknown"),
                        }),
                )
            })
            .when(state.can_edit && self.adding_link, |work| {
                work.child(self.link_form(cx))
            })
            // Turned in work shows the button too, but off: undo comes first.
            .when(state.can_edit || state.can_undo, |work| {
                work.child(self.attach_button(state.can_edit && may_edit, cx))
            })
    }

    fn attach_button(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let page = cx.entity();
        div().flex().child(
            Button::new("work-attach")
                .icon(symbol("attach_file", 16., theme::text_soft()))
                .label(tr("education.attach"))
                .disabled(!enabled)
                .dropdown_menu(move |menu, _, _| {
                    let (link, files) = (page.clone(), page.clone());
                    menu.item(PopupMenuItem::new(tr("education.attach_link")).on_click(
                        move |_, window, cx| {
                            link.update(cx, |page, cx| page.open_link_form(window, cx))
                        },
                    ))
                    .item(
                        PopupMenuItem::new(tr("education.attach_upload")).on_click(
                            move |_, _, cx| files.update(cx, |page, cx| page.pick_files(cx)),
                        ),
                    )
                }),
        )
    }

    /// A section that starts folded on returned work, where feedback comes first.
    fn folding(
        &self,
        part: Section,
        title: String,
        folds: bool,
        content: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        if !folds {
            return section(title).children(content);
        }
        let open = self.unfolded.contains(&part);
        let mark = if open {
            "keyboard_arrow_down"
        } else {
            "keyboard_arrow_right"
        };
        v_flex()
            .gap(px(8.))
            .child(
                h_flex()
                    .id(SharedString::from(format!("assignment-fold-{part:?}")))
                    .gap(px(4.))
                    .items_center()
                    .cursor_pointer()
                    .child(symbol(mark, 18., theme::text_soft()))
                    .child(heading(title))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.unfolded.remove(&part) {
                            this.unfolded.insert(part);
                        }
                        cx.notify();
                    })),
            )
            .when(open, |section| section.children(content))
    }

    fn detail_banners(&self, progress: &WorkProgress, cx: &mut Context<Self>) -> Vec<Div> {
        let education = &self.app.read(cx).education;
        let mut banners = Vec::new();
        if let Some(problem) = &education.open_problem {
            let mut text = problem_text(problem);
            if let Some(time) = education
                .work
                .loaded_at
                .filter(|_| education.open_item().is_some())
            {
                let saved = tr_with("education.saved_list", &[("time", &saved_time(time))]);
                text = format!("{text} {saved}");
            }
            banners.push(
                banner(theme::amber(), text).child(
                    Button::new("assignment-retry")
                        .label(tr("common.retry"))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
            );
        }
        let missing = education
            .open_item()
            .and_then(|item| item.submission.as_ref())
            .map(missing_files)
            .unwrap_or_default();
        if !missing.is_empty() {
            let names = missing.join(", ");
            let text = tr_with("education.notice_missing", &[("names", &names)]);
            banners.push(banner(theme::red_soft(), text));
        }
        if let Some(notice) = &progress.notice {
            let unchecked = matches!(notice, WorkNotice::Unchecked(_));
            banners.push(banner(theme::red_soft(), notice_text(notice)).when(
                unchecked && education.open_problem.is_none(),
                |banner| {
                    banner.child(
                        Button::new("assignment-check")
                            .label(tr("education.check_again"))
                            .disabled(education.open_loading)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                },
            ));
        }
        banners
    }

    pub(super) fn detail(&mut self, window_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let education = &self.app.read(cx).education;
        let Some(item) = education.open_item().cloned() else {
            let text = match &education.open_problem {
                Some(problem) => problem_text(problem),
                None => tr("education.loading"),
            };
            return v_flex()
                .size_full()
                .child(self.top_bar(None, true, cx))
                .child(centered(text))
                .into_any_element();
        };
        let id = item.assignment.id.clone();
        let class_name = education.class_name(&item.assignment.class_id).to_owned();
        let progress = education.progress(&id).cloned().unwrap_or_default();
        let may_edit = education.may_edit(&id);
        let block = education.turn_in_block(&id);
        let now = Utc::now();
        let state = work_state(&item, now);
        let returned = matches!(
            state.label,
            WorkLabel::Returned | WorkLabel::ReturnedForRevision
        );
        let state_in_bar = window_width >= STATE_IN_BAR_FROM;
        let two_columns = window_width >= TWO_COLUMNS_FROM;

        let facts: Vec<String> = [
            Some(due_text(&item, Zone::Local)),
            close_text(&item, now, Zone::Local),
        ]
        .into_iter()
        .flatten()
        .collect();
        let tags = item.assignment.categories.join(", ");
        let hint = block
            .filter(|_| state.turn_in.is_some())
            .and_then(block_text);
        let head = v_flex()
            .gap(px(5.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(item.assignment.title.clone()),
            )
            .child(quiet(facts.join(" · ")))
            .child(quiet(class_name))
            .when(!tags.is_empty(), |head| {
                head.child(tag(tags).text_size(px(13.)))
            })
            .when(!state_in_bar, |head| {
                let (text, color) = current_state(&item, &progress);
                head.child(div().text_size(px(13.)).text_color(color).child(text))
            })
            .children(hint.map(quiet));

        let instructions = match &item.assignment.instructions {
            Some(text) => {
                let blocks = self
                    .instruction_blocks(text, item.assignment.instructions_html)
                    .to_vec();
                v_flex()
                    .gap(px(8.))
                    .child(render_blocks(&blocks, "assignment-instructions", false, cx))
                    .when(
                        has_pictures(text, item.assignment.instructions_html),
                        |part| part.child(quiet(tr("education.pictures"))),
                    )
                    .into_any_element()
            }
            None => quiet(tr("education.none")).into_any_element(),
        };
        let instructions = self.folding(
            Section::Instructions,
            tr("education.instructions"),
            returned,
            vec![instructions],
            cx,
        );
        let files: Vec<AnyElement> = item
            .assignment
            .resources
            .iter()
            // A student gets an own copy of these in "My work".
            .filter(|resource| !resource.student_copy)
            .map(|resource| {
                self.resource_row("material", resource, None, cx)
                    .into_any_element()
            })
            .collect();
        let materials = (!files.is_empty()).then(|| {
            self.folding(
                Section::Materials,
                tr("education.materials"),
                returned,
                files,
                cx,
            )
        });
        let feedback = item
            .submission
            .as_ref()
            .and_then(|own| Some((own.feedback.as_ref()?, own.feedback_html)))
            .map(|(text, html)| {
                let blocks = text_blocks(text, html);
                section(tr("education.feedback"))
                    .child(render_blocks(&blocks, "assignment-feedback", false, cx))
                    .when(has_pictures(text, html), |part| {
                        part.child(quiet(tr("education.pictures")))
                    })
            });
        let points = section(tr("education.points_title")).child(quiet(
            points_text(&item).unwrap_or_else(|| tr("education.no_points")),
        ));
        let work = self.own_work(&item, state, &progress, may_edit, cx);

        // Returned work: what the teacher said comes first, the task folds away beside it.
        let (main, side) = if returned {
            (
                column().children(feedback).child(work).child(points),
                column().child(instructions).children(materials),
            )
        } else {
            (
                column()
                    .children(feedback)
                    .child(instructions)
                    .children(materials)
                    .child(work),
                column().child(points),
            )
        };
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .max_w(px(TEXT_WIDTH))
            .gap(px(20.))
            .children(self.detail_banners(&progress, cx))
            .child(head)
            .child(main);
        let body = if two_columns {
            h_flex()
                .w_full()
                .items_start()
                .p(px(PAGE_PADDING))
                .gap(px(40.))
                .child(main)
                .child(side.w(px(SIDE_WIDTH)).flex_none())
        } else {
            v_flex()
                .w_full()
                .p(px(PAGE_PADDING))
                .gap(px(20.))
                .child(main)
                .child(side.max_w(px(TEXT_WIDTH)))
        };
        let droppable = state.can_edit && may_edit;
        v_flex()
            .size_full()
            .child(self.top_bar(Some((&item, state, &progress, may_edit)), state_in_bar, cx))
            .child(div().w_full().h(px(1.)).flex_none().bg(theme::border()))
            .child(
                with_top_edge(
                    div()
                        .id("assignment-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .track_scroll(&self.detail_scroll)
                        .child(body),
                    &self.detail_scroll,
                    DETAIL_DIVIDER,
                )
                .into_any_element(),
            )
            .when(droppable, |page| {
                page.drag_over::<ExternalPaths>(|style, _, _, _| style.bg(theme::drop_background()))
                    .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                        this.add_files(dropped.paths().to_vec(), cx)
                    }))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::link_address;

    #[test]
    fn a_link_needs_a_web_address() {
        assert_eq!(
            link_address(" example.org/a ").as_deref(),
            Some("https://example.org/a")
        );
        assert_eq!(
            link_address("http://example.org").as_deref(),
            Some("http://example.org/")
        );
        for refused in [
            "",
            "two words",
            "file:///etc/passwd",
            "javascript://x.y",
            "localhost",
        ] {
            assert_eq!(link_address(refused), None, "{refused}");
        }
    }
}
