//! Assignments of a student: the list over all classes and the page of one assignment.

mod detail;
mod labels;

#[cfg(test)]
pub use detail::TURN_IN_TAG;

use std::time::Duration;

use app_base::format::Zone;
use app_ui_kit::render::{Block, layout_blocks};
use chrono::Utc;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use teams_core::education::{WorkItem, WorkTab};

use super::scroll_edge::with_top_edge;
use super::widgets::symbol;
use crate::app_state::{AppEvent, AppState};
use crate::i18n::{tr, tr_with};
use crate::theme;
use labels::{due_text, empty_text, points_text, problem_text, status_text, tab_text};

pub const ASSIGNMENTS_TAG: &str = "shell/islands/main";
pub const ASSIGNMENTS_ROW_TAG: &str = "shell/islands/main/assignments-row";
const LIST_DIVIDER: &str = "shell/islands/main/assignments/divider-scroll";
const HEADER_HEIGHT: f32 = 60.;
const PAGE_PADDING: f32 = 20.;
const PILL_HEIGHT: f32 = 26.;
const ROW_HEIGHT: f32 = 64.;
const SEARCH_WIDTH: f32 = 220.;
const TABS: [WorkTab; 3] = [WorkTab::Upcoming, WorkTab::PastDue, WorkTab::Completed];
/// Reads the shown page again while it stays open: states change on other devices.
const REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);

pub struct AssignmentsPage {
    app: Entity<AppState>,
    tab: WorkTab,
    class_id: Option<String>,
    search: Entity<InputState>,
    link_url: Entity<InputState>,
    link_name: Entity<InputState>,
    adding_link: bool,
    link_invalid: bool,
    /// The instructions the blocks were laid out from.
    instructions: Option<(String, Vec<Block>)>,
    shown: bool,
    scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
    _refresh: Option<Task<()>>,
}

impl AssignmentsPage {
    pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |key: &str| {
            let hint = tr(key);
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let search = input("education.search");
        let link_url = input("education.link_address");
        let link_name = input("education.link_name");
        let subscriptions = vec![
            cx.subscribe(&app, |this, _, event: &AppEvent, cx| {
                if this.shown && matches!(event, AppEvent::Education | AppEvent::Refresh) {
                    cx.notify();
                }
            }),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&link_url, window, |this, _, event, window, cx| {
                this.on_link_input(event, window, cx)
            }),
            cx.subscribe_in(&link_name, window, |this, _, event, window, cx| {
                this.on_link_input(event, window, cx)
            }),
        ];
        AssignmentsPage {
            app,
            tab: WorkTab::Upcoming,
            class_id: None,
            search,
            link_url,
            link_name,
            adding_link: false,
            link_invalid: false,
            instructions: None,
            shown: false,
            scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
            _refresh: None,
        }
    }

    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        self._refresh = shown.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH_INTERVAL).await;
                    if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        if shown {
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.app.update(cx, |state, cx| {
            if state.education.open.is_some() {
                state.reload_open_assignment(cx);
            } else {
                state.refresh_class_work(cx);
            }
        });
    }

    fn open(&mut self, item: &WorkItem, cx: &mut Context<Self>) {
        self.close_link_form(cx);
        self.detail_scroll = ScrollHandle::new();
        let (class_id, id) = (item.assignment.class_id.clone(), item.assignment.id.clone());
        self.app
            .update(cx, |state, cx| state.open_assignment(&class_id, &id, cx));
        cx.notify();
    }

    fn instruction_blocks(&mut self, text: &str, html: bool) -> &[Block] {
        if self
            .instructions
            .as_ref()
            .is_none_or(|(known, _)| known != text)
        {
            let source = if html {
                text.to_owned()
            } else {
                teams_core::plain_text_to_html(text)
            };
            let blocks = layout_blocks(&teams_core::html_to_spans(&source));
            self.instructions = Some((text.to_owned(), blocks));
        }
        self.instructions
            .as_ref()
            .map_or(&[], |(_, blocks)| blocks.as_slice())
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let loading = self.app.read(cx).education.loading;
        h_flex()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .px(px(PAGE_PADDING))
            .gap(px(12.))
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(tr("education.title")),
            )
            .child(
                div()
                    .w(px(SEARCH_WIDTH))
                    .child(Input::new(&self.search).cleanable(true)),
            )
            .child(refresh_button(loading, cx))
    }

    fn filters(&self, cx: &mut Context<Self>) -> Div {
        let education = &self.app.read(cx).education;
        let mut classes: Vec<(Option<String>, String)> = education
            .work
            .classes
            .iter()
            .map(|class| (Some(class.id.clone()), class.name.clone()))
            .collect();
        classes.insert(0, (None, tr("education.all_classes")));
        let tabs = TABS.map(|tab| {
            pill(
                format!("assignments-tab-{tab:?}"),
                tab_text(tab),
                self.tab == tab,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tab = tab;
                this.scroll = ScrollHandle::new();
                cx.notify();
            }))
        });
        let shows_classes = classes.len() > 2;
        let classes = classes.into_iter().enumerate().map(|(index, (id, name))| {
            pill(
                format!("assignments-class-{index}"),
                name,
                self.class_id == id,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.class_id = id.clone();
                this.scroll = ScrollHandle::new();
                cx.notify();
            }))
        });
        v_flex()
            .flex_none()
            .px(px(PAGE_PADDING))
            .py(px(12.))
            .gap(px(8.))
            .child(h_flex().flex_wrap().gap(px(6.)).children(tabs))
            .when(shows_classes, |filters| {
                filters.child(h_flex().flex_wrap().gap(px(6.)).children(classes))
            })
    }

    fn row(&self, item: &WorkItem, class_name: &str, cx: &mut Context<Self>) -> AnyElement {
        let now = Utc::now();
        let opened = item.clone();
        let status = status_text(item, now, Zone::Local);
        h_flex()
            .id(SharedString::from(format!(
                "assignment-{}",
                item.assignment.id
            )))
            .debug_selector(|| ASSIGNMENTS_ROW_TAG.into())
            .min_h(px(ROW_HEIGHT))
            .flex_none()
            .px(px(12.))
            .py(px(8.))
            .gap(px(12.))
            .items_center()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|row| row.bg(theme::row_hover()))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(item.assignment.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(theme::text_muted())
                            .child(format!(
                                "{class_name} · {}",
                                due_text(item, now, Zone::Local)
                            )),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .max_w(relative(0.45))
                    .items_end()
                    .gap(px(3.))
                    .text_size(px(12.5))
                    .children(
                        status.map(|(text, color)| div().truncate().text_color(color).child(text)),
                    )
                    .children(
                        points_text(item)
                            .map(|text| div().text_color(theme::text_muted()).child(text)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open(&opened, cx)))
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.read(cx).value().to_string();
        let education = &self.app.read(cx).education;
        let items: Vec<(WorkItem, String)> = education
            .tab_items(self.tab, self.class_id.as_deref(), &query, Utc::now())
            .into_iter()
            .map(|item| {
                let name = education.class_name(&item.assignment.class_id);
                (item.clone(), name.to_owned())
            })
            .collect();
        let first_load = education.loading && education.work.loaded_at.is_none();
        if items.is_empty() {
            let text = if first_load {
                tr("education.loading")
            } else if education.load_problem.is_some() && education.work.loaded_at.is_none() {
                String::new()
            } else if query.trim().is_empty() {
                empty_text(self.tab)
            } else {
                tr("education.no_match")
            };
            return centered(text).into_any_element();
        }
        let rows: Vec<AnyElement> = items
            .iter()
            .map(|(item, class_name)| self.row(item, class_name, cx))
            .collect();
        with_top_edge(
            div()
                .id("assignments-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .track_scroll(&self.scroll)
                .child(
                    v_flex()
                        .px(px(PAGE_PADDING - 12.))
                        .py(px(8.))
                        .gap(px(2.))
                        .children(rows),
                ),
            &self.scroll,
            LIST_DIVIDER,
        )
        .into_any_element()
    }

    /// Says when the list is a saved one, or a class is missing from it.
    fn list_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let education = &self.app.read(cx).education;
        let text = if let Some(problem) = &education.load_problem {
            let reason = problem_text(problem);
            match education.work.loaded_at {
                Some(time) => {
                    let time = saved_time(time);
                    let saved = tr_with("education.saved_list", &[("time", &time)]);
                    format!("{reason} {saved}")
                }
                None => reason,
            }
        } else if education.work.unread_classes.is_empty() {
            return None;
        } else {
            let names: Vec<&str> = education
                .work
                .unread_classes
                .iter()
                .map(|id| education.class_name(id))
                .collect();
            tr_with("education.unread_classes", &[("names", &names.join(", "))])
        };
        let retry = Button::new("assignments-retry")
            .label(tr("common.retry"))
            .disabled(education.loading)
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        Some(
            banner(theme::amber(), text)
                .child(retry)
                .mx(px(PAGE_PADDING))
                .mb(px(8.)),
        )
    }
}

fn saved_time(time: chrono::DateTime<Utc>) -> String {
    let local = Zone::Local.at(time);
    format!(
        "{}, {}",
        app_base::format::weekday_date_label(local.date_naive()),
        local.format(app_base::format::clock_format())
    )
}

fn refresh_button(loading: bool, cx: &mut Context<AssignmentsPage>) -> Stateful<Div> {
    let color = if loading {
        theme::text_faint()
    } else {
        theme::text_soft()
    };
    icon_button(
        "assignments-refresh",
        "refresh",
        color,
        tr("education.refresh"),
    )
    .when(!loading, |button| {
        button.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
    })
}

fn icon_button(id: impl Into<ElementId>, name: &str, color: Hsla, hint: String) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|button| button.bg(theme::row_hover()))
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
        .child(symbol(name, 18., color))
}

fn pill(id: String, text: String, selected: bool) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .h(px(PILL_HEIGHT))
        .max_w(px(260.))
        .px(px(12.))
        .flex()
        .flex_none()
        .items_center()
        .rounded_full()
        .cursor_pointer()
        .text_size(px(12.5))
        .when(selected, |pill| {
            pill.bg(theme::accent()).text_color(theme::on_accent())
        })
        .when(!selected, |pill| {
            pill.bg(theme::surface_raised())
                .text_color(theme::text_soft())
                .hover(|pill| pill.bg(theme::border_strong()))
        })
        .child(div().truncate().child(text))
}

fn centered(text: String) -> Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p(px(PAGE_PADDING))
        .text_size(px(13.))
        .text_color(theme::text_muted())
        .child(text)
}

fn banner(color: Hsla, text: String) -> Div {
    h_flex()
        .flex_none()
        .px(px(12.))
        .py(px(10.))
        .gap(px(12.))
        .items_center()
        .rounded(px(8.))
        .bg(theme::surface_raised())
        .text_size(px(13.))
        .child(symbol("warning", 18., color).flex_none())
        .child(div().flex_1().min_w_0().child(text))
}

impl Render for AssignmentsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = v_flex()
            .debug_selector(|| ASSIGNMENTS_TAG.into())
            .size_full()
            .min_w_0()
            .rounded(px(10.))
            .bg(theme::surface())
            .overflow_hidden();
        if self.app.read(cx).education.open.is_some() {
            return page.child(self.detail(cx));
        }
        page.child(self.header(cx))
            .child(div().w_full().h(px(1.)).flex_none().bg(theme::border()))
            .child(self.filters(cx))
            .children(self.list_banner(cx))
            .child(self.list(cx))
    }
}
