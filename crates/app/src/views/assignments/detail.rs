use std::path::{Path, PathBuf};

use app_base::format::Zone;
use app_ui_kit::render::render_blocks;
use chrono::Utc;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use teams_core::education::{EduResource, WorkItem, WorkState, work_state};

use super::labels::{
    block_text, close_text, due_text, notice_text, points_text, problem_text, resource_symbol,
    status_text, turn_in_text, upload_problem_text,
};
use super::{
    AssignmentsPage, HEADER_HEIGHT, PAGE_PADDING, banner, centered, icon_button, refresh_button,
    saved_time,
};
use crate::education::{UploadState, WorkAction, WorkNotice, WorkProgress, WorkUpload};
use crate::i18n::{tr, tr_with};
use crate::theme;
use crate::views::attachment_tray::read_attachment;
use crate::views::scroll_edge::with_top_edge;
use crate::views::widgets::symbol;

pub const TURN_IN_TAG: &str = "shell/islands/main/assignment-bar";
const DETAIL_DIVIDER: &str = "shell/islands/main/assignment/divider-scroll";
/// Text wider than this is hard to read on a wide window.
const TEXT_WIDTH: f32 = 760.;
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.link_invalid = false;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.confirm_link(window, cx),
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

    fn confirm_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let Some(url) = link_address(&self.link_url.read(cx).value()) else {
            self.link_invalid = true;
            return cx.notify();
        };
        let name = self.link_name.read(cx).value().trim().to_owned();
        let name = if name.is_empty() { url.clone() } else { name };
        self.with_open(cx, |state, id, cx| state.add_work_link(id, name, url, cx));
        self.close_link_form(cx);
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

    fn detail_header(&self, title: String, class_name: String, cx: &mut Context<Self>) -> Div {
        let education = &self.app.read(cx).education;
        let loading = education.open_loading;
        let in_teams = education
            .open_item()
            .is_some_and(|item| item.assignment.web_url.is_some());
        h_flex()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .px(px(PAGE_PADDING - 6.))
            .gap(px(8.))
            .items_center()
            .child(
                icon_button(
                    "assignment-back",
                    "arrow_back",
                    theme::text_soft(),
                    tr("education.back"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app.update(cx, |state, cx| {
                        state.close_assignment(cx);
                        state.refresh_class_work(cx);
                    });
                    this.close_link_form(cx);
                })),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(theme::text_muted())
                            .child(class_name),
                    ),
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
    }

    fn resource_row(
        &self,
        prefix: &str,
        resource: &EduResource,
        removable: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let opened = resource.clone();
        let removed = resource.id.clone();
        file_row(format!("{prefix}-{}", resource.id))
            .cursor_pointer()
            .hover(|row| row.bg(theme::row_hover()))
            .child(symbol(resource_symbol(resource.kind), 18., theme::accent_text()).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(resource.name.clone()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.app
                    .update(cx, |state, cx| state.open_work_resource(&opened, cx))
            }))
            .children(removable.map(|enabled| {
                let color = if enabled {
                    theme::text_soft()
                } else {
                    theme::text_faint()
                };
                icon_button(
                    SharedString::from(format!("remove-{}", resource.id)),
                    "close",
                    color,
                    tr("common.remove"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if enabled {
                        let id = removed.clone();
                        this.with_open(cx, |state, work, cx| state.remove_work(work, &id, cx));
                    }
                }))
            }))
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
                            .on_click(
                                cx.listener(|this, _, window, cx| this.confirm_link(window, cx)),
                            ),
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
        // What counts after a turn-in is what the server lists as turned in.
        let resources = item.submission.as_ref().map_or(&[][..], |submission| {
            if state.can_edit || submission.submitted_resources.is_empty() {
                &submission.resources
            } else {
                &submission.submitted_resources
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
                        .child(tr("education.no_work")),
                )
            })
            .when(state.can_edit && self.adding_link, |work| {
                work.child(self.link_form(cx))
            })
            .when(state.can_edit, |work| {
                work.child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            Button::new("work-add-files")
                                .label(tr("education.add_files"))
                                .disabled(!may_edit)
                                .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                        )
                        .when(!self.adding_link, |buttons| {
                            buttons.child(
                                Button::new("work-add-link")
                                    .label(tr("education.add_link"))
                                    .disabled(!may_edit)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_link_form(window, cx)
                                    })),
                            )
                        }),
                )
            })
    }

    fn turn_in_bar(
        &self,
        item: &WorkItem,
        state: WorkState,
        progress: &WorkProgress,
        may_edit: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = match progress.action {
            Some(WorkAction::TurningIn) => Some((tr("education.turning_in"), theme::text_muted())),
            Some(WorkAction::Undoing) => Some((tr("education.undoing"), theme::text_muted())),
            Some(WorkAction::AddingLink) => {
                Some((tr("education.adding_link"), theme::text_muted()))
            }
            None if matches!(progress.notice, Some(WorkNotice::Unchecked(_))) => {
                Some((tr("education.state_unknown"), theme::amber()))
            }
            None => status_text(item, Utc::now(), Zone::Local),
        };
        let block = self
            .app
            .read(cx)
            .education
            .turn_in_block(&item.assignment.id);
        let group = item
            .submission
            .as_ref()
            .is_some_and(|submission| submission.group);
        let hint = block
            .filter(|_| state.turn_in.is_some())
            .and_then(block_text);
        h_flex()
            .debug_selector(|| TURN_IN_TAG.into())
            .flex_none()
            .min_h(px(60.))
            .px(px(PAGE_PADDING))
            .py(px(12.))
            .gap(px(12.))
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .children(status.map(|(text, color)| {
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(text)
                    }))
                    .children(hint.map(|hint| {
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_muted())
                            .child(hint)
                    })),
            )
            .children(state.turn_in.map(|kind| {
                Button::new("work-turn-in")
                    .label(turn_in_text(kind, group))
                    .primary()
                    .disabled(block.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_open(cx, |state, id, cx| state.turn_in_work(id, cx))
                    }))
            }))
            .when(state.can_undo, |bar| {
                bar.child(
                    Button::new("work-undo")
                        .label(tr("education.undo"))
                        .disabled(!may_edit)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.with_open(cx, |state, id, cx| state.undo_turn_in(id, cx))
                        })),
                )
            })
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

    pub(super) fn detail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let education = &self.app.read(cx).education;
        let Some(item) = education.open_item().cloned() else {
            let text = match &education.open_problem {
                Some(problem) => problem_text(problem),
                None => tr("education.loading"),
            };
            return v_flex()
                .size_full()
                .child(self.detail_header(tr("education.title"), String::new(), cx))
                .child(centered(text))
                .into_any_element();
        };
        let id = item.assignment.id.clone();
        let class_name = education.class_name(&item.assignment.class_id).to_owned();
        let progress = education.progress(&id).cloned().unwrap_or_default();
        let may_edit = education.may_edit(&id);
        let now = Utc::now();
        let state = work_state(&item, now);
        let facts: Vec<String> = [
            Some(due_text(&item, now, Zone::Local)),
            close_text(&item, now, Zone::Local),
            points_text(&item),
        ]
        .into_iter()
        .flatten()
        .collect();
        let instructions = item.assignment.instructions.as_ref().map(|text| {
            let blocks = self
                .instruction_blocks(text, item.assignment.instructions_html)
                .to_vec();
            section(tr("education.instructions")).child(render_blocks(
                &blocks,
                "assignment-instructions",
                false,
                cx,
            ))
        });
        let files: Vec<Stateful<Div>> = item
            .assignment
            .resources
            .iter()
            // A student gets an own copy of these in "My work".
            .filter(|resource| !resource.student_copy)
            .map(|resource| self.resource_row("material", resource, None, cx))
            .collect();
        let feedback = item
            .submission
            .as_ref()
            .and_then(|submission| submission.feedback.as_ref())
            .map(|text| {
                let blocks = app_ui_kit::render::layout_blocks(&teams_core::html_to_spans(text));
                section(tr("education.feedback")).child(render_blocks(
                    &blocks,
                    "assignment-feedback",
                    false,
                    cx,
                ))
            });
        let body = v_flex()
            .w_full()
            .max_w(px(TEXT_WIDTH))
            .p(px(PAGE_PADDING))
            .gap(px(20.))
            .children(self.detail_banners(&progress, cx))
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(theme::text_soft())
                    .child(facts.join(" · ")),
            )
            .children(feedback)
            .children(instructions)
            .when(!files.is_empty(), |body| {
                body.child(section(tr("education.materials")).children(files))
            })
            .child(self.own_work(&item, state, &progress, may_edit, cx));
        let droppable = state.can_edit && may_edit;
        v_flex()
            .size_full()
            .child(self.detail_header(item.assignment.title.clone(), class_name, cx))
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
            .child(div().w_full().h(px(1.)).flex_none().bg(theme::border()))
            .child(self.turn_in_bar(&item, state, &progress, may_edit, cx))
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
