//! Assignments of a student: the list over all classes and the page of one assignment.

mod detail;
mod labels;

pub use detail::TURN_IN_TAG;

use std::collections::HashSet;
use std::time::Duration;

use app_base::format::Zone;
use app_base::format::team_initials;
use app_ui_kit::render::{Block, layout_blocks};
use chrono::Utc;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use teams_core::education::{WorkItem, WorkLabel, WorkTab, work_state};

use crate::app_state::{AppEvent, AppState};
use crate::i18n::{tr, tr_with};
use crate::theme;
use app_ui_kit::scroll_edge::with_top_edge;
use app_ui_kit::widgets::symbol;
use labels::{badge_text, empty_text, group_title, points_text, problem_text, row_time, tab_text};

pub const ASSIGNMENTS_TAG: &str = "shell/islands/main";
pub const ASSIGNMENTS_LIST_TAG: &str = "shell/islands/main/assignments-list";
const LIST_DIVIDER: &str = "shell/islands/main/assignments/divider-scroll";
const HEADER_HEIGHT: f32 = 60.;
const PAGE_PADDING: f32 = 20.;
const PILL_HEIGHT: f32 = 26.;
const ROW_HEIGHT: f32 = 76.;
const CLASS_BADGE_SIZE: f32 = 36.;
const SEARCH_WIDTH: f32 = 220.;
const TABS: [WorkTab; 3] = [WorkTab::Upcoming, WorkTab::PastDue, WorkTab::Completed];
/// Reads the shown page again while it stays open: states change on other devices.
const REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Section {
    Instructions,
    Materials,
}

pub struct AssignmentsPage {
    app: Entity<AppState>,
    tab: WorkTab,
    class_id: Option<String>,
    search: Entity<InputState>,
    link_url: Entity<InputState>,
    link_name: Entity<InputState>,
    adding_link: bool,
    link_invalid: bool,
    /// The student closed the hint about past due work.
    past_due_hint_closed: bool,
    /// Sections of returned work the student opened: they start folded, as in Teams.
    unfolded: HashSet<Section>,
    /// The instructions the blocks were laid out from.
    instructions: Option<(String, Vec<Block>)>,
    shown: bool,
    scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
    _refresh: Option<Task<()>>,
}

/// A teacher's text, as HTML or plain.
fn text_blocks(text: &str, html: bool) -> Vec<Block> {
    let source = if html {
        text.to_owned()
    } else {
        teams_core::plain_text_to_html(text)
    };
    layout_blocks(&teams_core::html_to_spans(&source))
}

/// Pictures are not loaded, so the page says that there are some.
fn has_pictures(text: &str, html: bool) -> bool {
    html && text.to_ascii_lowercase().contains("<img")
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
            past_due_hint_closed: false,
            unfolded: HashSet::new(),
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
        self.unfolded.clear();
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
            self.instructions = Some((text.to_owned(), text_blocks(text, html)));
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

    fn show_tab(&mut self, tab: WorkTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.scroll = ScrollHandle::new();
        cx.notify();
    }

    /// In Upcoming, work that is already late is easy to miss.
    fn past_due_hint(&self, cx: &mut Context<Self>) -> Option<Div> {
        let education = &self.app.read(cx).education;
        let count = education
            .tab_items(WorkTab::PastDue, None, "", Utc::now())
            .len();
        if self.tab != WorkTab::Upcoming || self.past_due_hint_closed || count == 0 {
            return None;
        }
        Some(
            banner(theme::red_soft(), tr("education.past_due_hint"))
                .mx(px(PAGE_PADDING))
                .mb(px(8.))
                .child(
                    Button::new("past-due-view")
                        .label(tr("education.past_due_view"))
                        .on_click(
                            cx.listener(|this, _, _, cx| this.show_tab(WorkTab::PastDue, cx)),
                        ),
                )
                .child(
                    icon_button(
                        "past-due-close",
                        "close",
                        theme::text_soft(),
                        tr("common.close"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.past_due_hint_closed = true;
                        cx.notify();
                    })),
                ),
        )
    }

    fn filters(&self, cx: &mut Context<Self>) -> Div {
        let education = &self.app.read(cx).education;
        let mut classes: Vec<(Option<String>, String)> = education
            .work
            .classes
            .iter()
            .filter(|class| !class.name.is_empty())
            .map(|class| (Some(class.id.clone()), class.name.clone()))
            .collect();
        classes.insert(0, (None, tr("education.all_classes")));
        let has_past_due = !education
            .tab_items(WorkTab::PastDue, None, "", Utc::now())
            .is_empty();
        let tabs = TABS.map(|tab| {
            let dot = tab == WorkTab::PastDue && self.tab != tab && has_past_due;
            pill(
                format!("assignments-tab-{tab:?}"),
                tab_text(tab),
                self.tab == tab,
            )
            .when(dot, |pill| {
                pill.gap(px(6.))
                    .child(div().size(px(6.)).rounded_full().bg(theme::red()))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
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
        let time = row_time(item, self.tab, Zone::Local);
        let late = self.tab == WorkTab::PastDue
            && !matches!(work_state(item, now).label, WorkLabel::ReturnedForRevision);
        let tags = item.assignment.categories.join(", ");
        h_flex()
            .id(SharedString::from(format!(
                "assignment-{}",
                item.assignment.id
            )))
            .min_h(px(ROW_HEIGHT))
            .flex_none()
            .px(px(14.))
            .py(px(10.))
            .gap(px(12.))
            .rounded(px(8.))
            .bg(theme::surface_raised())
            .cursor_pointer()
            .hover(|row| row.bg(theme::row_hover()))
            .child(class_badge(&item.assignment.class_id, class_name))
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
                        h_flex()
                            .gap(px(8.))
                            .text_size(px(12.5))
                            .text_color(if late {
                                theme::red_soft()
                            } else {
                                theme::text_soft()
                            })
                            .children(time.map(|time| div().flex_none().child(time)))
                            .when(!tags.is_empty(), |line| line.child(tag(tags))),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(theme::text_muted())
                            .child(class_name.to_owned()),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .max_w(relative(0.4))
                    .items_end()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .children(badge_text(item, now).map(|(text, color)| state_badge(text, color)))
                    .children(
                        points_text(item)
                            .map(|text| div().text_color(theme::text_muted()).child(text)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open(&opened, cx)))
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = Utc::now();
        let query = self.search.read(cx).value().to_string();
        let education = &self.app.read(cx).education;
        let items: Vec<(WorkItem, String)> = education
            .tab_items(self.tab, self.class_id.as_deref(), &query, now)
            .into_iter()
            .map(|item| {
                let name = education.class_name(&item.assignment.class_id);
                (item.clone(), name.to_owned())
            })
            .collect();
        if items.is_empty() {
            let text = if education.work.loaded_at.is_none() {
                // Nothing was read yet: "nothing is due" would be a guess.
                match education.load_problem {
                    Some(_) => String::new(),
                    None => tr("education.loading"),
                }
            } else if query.trim().is_empty() {
                empty_text(self.tab)
            } else {
                tr("education.no_match")
            };
            return centered(text).into_any_element();
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut group = None;
        for (item, class_name) in &items {
            let title = group_title(item.assignment.due_at, self.tab, now, Zone::Local);
            if group.as_ref() != Some(&title) {
                rows.push(group_header(&title, rows.is_empty()));
                group = Some(title);
            }
            rows.push(self.row(item, class_name, cx));
        }
        // The marker sits around the scroller: on it, it would measure the whole content.
        v_flex()
            .debug_selector(|| ASSIGNMENTS_LIST_TAG.into())
            .flex_1()
            .min_h_0()
            .child(with_top_edge(
                div()
                    .id("assignments-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .track_scroll(&self.scroll)
                    .child(
                        v_flex()
                            .px(px(PAGE_PADDING))
                            .pb(px(PAGE_PADDING))
                            .gap(px(6.))
                            .children(rows),
                    ),
                &self.scroll,
                LIST_DIVIDER,
            ))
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

fn group_header((date, beside): &(String, String), first: bool) -> AnyElement {
    h_flex()
        .flex_none()
        .pt(px(if first { 4. } else { 14. }))
        .pb(px(4.))
        .gap(px(8.))
        .items_baseline()
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::BOLD)
                .child(date.clone()),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(theme::text_muted())
                .child(beside.clone()),
        )
        .into_any_element()
}

fn class_badge(class_id: &str, name: &str) -> Div {
    div()
        .size(px(CLASS_BADGE_SIZE))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(theme::avatar_color(theme::palette_index(class_id)))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::white())
        .child(team_initials(name))
}

fn tag(text: String) -> Div {
    h_flex()
        .min_w_0()
        .gap(px(4.))
        .items_center()
        .text_color(theme::accent_text())
        .child(symbol("sell", 13., theme::accent_text()).flex_none())
        .child(div().truncate().child(text))
}

fn state_badge(text: String, color: Hsla) -> Div {
    div()
        .px(px(8.))
        .py(px(2.))
        .max_w_full()
        .rounded(px(6.))
        .bg(color.opacity(0.16))
        .text_color(color)
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().truncate().child(text))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window_width = f32::from(window.viewport_size().width);
        let page = v_flex()
            .debug_selector(|| ASSIGNMENTS_TAG.into())
            .size_full()
            .min_w_0()
            .rounded(px(10.))
            .bg(theme::surface())
            .overflow_hidden();
        if self.app.read(cx).education.open.is_some() {
            return page.child(self.detail(window_width, cx));
        }
        page.child(self.header(cx))
            .child(div().w_full().h(px(1.)).flex_none().bg(theme::border()))
            .child(self.filters(cx))
            .children(self.list_banner(cx))
            .children(self.past_due_hint(cx))
            .child(self.list(cx))
    }
}
