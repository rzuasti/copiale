//! The chat list, its search and the connection status.

use std::time::Duration;

use copiale_core::{ChatState, Command, ConversationSummary, Peer};
use gpui_kit::base::{Easing, Presence, PresencePhase, Transition};
use gpui_kit::component::input::{Escape, Input};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Focusable as _, Hsla, InteractiveElement as _, IntoElement,
    MouseMoveEvent, ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, canvas, div, px, rems,
};

use crate::chat::layout::Spacing;
use crate::chat::model::{Connection, Overlay, title};
use crate::drawer::drawer;
use crate::icons::IconName;
use crate::settings::Settings;
use crate::theme::ActivePalette as _;

use super::{
    ChatView, FocusSearch, NewChat, OpenSettings, SEARCHING, SearchNext, SearchPrevious, full_size,
    icon_button,
};

/// Height of the strip at the sidebar's top where resting reveals search.
const SEARCH_STRIP: Pixels = px(8.);
/// How long the pointer rests in the strip before search shows, so passing
/// through to the first chat doesn't cover it.
const SEARCH_DWELL: Duration = Duration::from_millis(250);
/// How long search takes to slide in or out.
const SEARCH_SLIDE: Duration = Duration::from_millis(260);

const SIDEBAR_WIDTH: Pixels = px(260.);
/// How long the chat list takes to slide in or out between layouts.
const SIDEBAR_SLIDE: Duration = Duration::from_millis(220);
/// Space around the chat rows, on every side.
const ROW_INSET: Pixels = px(6.);
/// About concentric with common window corners, less the inset.
const ROW_RADIUS: Pixels = px(8.);
/// Width of the open chat's bar.
const ROW_BAR: Pixels = px(3.);

impl ChatView {
    /// Focuses search; the palette stands in while the chat list is hidden.
    pub(super) fn focus_search(
        &mut self,
        _: &FocusSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.layout.shows_chat_list() {
            return self.open_palette(window, cx);
        }
        self.inputs()
            .search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    /// Clears the search and returns to the composer.
    fn dismiss_search(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        self.inputs()
            .search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.chat.set_search("");
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn search_previous(&mut self, _: &SearchPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.chat.search_step(-1);
        cx.notify();
    }

    fn search_next(&mut self, _: &SearchNext, _: &mut Window, cx: &mut Context<Self>) {
        self.chat.search_step(1);
        cx.notify();
    }

    /// Reveals search over the list once the pointer rests at the sidebar's
    /// top; it hides when the pointer moves below it.
    fn on_sidebar_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let y = event.position.y - self.sidebar_top.get();
        if y < SEARCH_STRIP {
            if !self.search_hovered && self.search_dwell.is_none() {
                self.search_dwell = Some(cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(SEARCH_DWELL).await;
                    view.update(cx, |view, cx| {
                        view.search_dwell = None;
                        view.set_search_hovered(true, cx);
                    })
                    .ok();
                }));
            }
        } else {
            self.search_dwell = None;
            if y > self.search_height.get() {
                self.set_search_hovered(false, cx);
            }
        }
    }

    fn set_search_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.search_hovered != hovered {
            self.search_hovered = hovered;
            cx.notify();
        }
    }

    /// Search shows while hovered, focused or in use.
    pub fn search_visible(&self, window: &Window, cx: &App) -> bool {
        let search = self.inputs().search.read(cx);
        self.search_hovered
            || !search.value().is_empty()
            || search.focus_handle(cx).is_focused(window)
    }

    pub(super) fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // While searching, the highlight picks; otherwise it marks the open chat.
        let searching = self
            .inputs()
            .search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let highlighted = if searching {
            self.chat.search_selected()
        } else {
            self.chat.open_id()
        };
        let rows: Vec<_> = self
            .chat
            .conversations()
            .map(|summary| self.render_conversation(summary, highlighted == Some(summary.id), cx))
            .collect();
        let empty = rows.is_empty().then(|| {
            let text = if self.chat.has_conversations() {
                "No matches"
            } else {
                "No chats yet"
            };
            div()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(cx.palette().text_muted)
                .child(text)
        });

        let presence = Presence::new("search-drawer", self.search_visible(window, cx))
            .transition(Transition::new(SEARCH_SLIDE).easing(drawer_easing()))
            .sample(window, cx);
        // A never-shown drawer starts out exiting at 0.
        let rendered = match presence.phase {
            PresencePhase::Absent => false,
            PresencePhase::Exiting => presence.progress > 0.,
            PresencePhase::Entering | PresencePhase::Present => true,
        };
        let height = self.search_height.clone();
        let search = rendered.then(|| {
            div().absolute().top_0().left_0().right_0().child(drawer(
                "search-drawer",
                presence.progress,
                div()
                    .id("search")
                    .relative()
                    .key_context(SEARCHING)
                    .p_2()
                    .bg(cx.palette().sidebar)
                    .border_b_1()
                    .border_color(cx.palette().border)
                    .on_action(cx.listener(Self::dismiss_search))
                    .on_action(cx.listener(Self::search_previous))
                    .on_action(cx.listener(Self::search_next))
                    .child(
                        canvas(
                            move |bounds, _, _| height.set(bounds.size.height),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(Input::new(&self.inputs().search).small().cleanable(true))
                    .test_support(),
            ))
        });
        // Search lies over the list, unless in use: then the list makes room.
        let in_use = searching || !self.inputs().search.read(cx).value().is_empty();
        let room = if in_use && rendered {
            self.search_height.get() * presence.progress
        } else {
            px(0.)
        };
        let top = self.sidebar_top.clone();

        v_flex()
            .id("sidebar")
            .relative()
            .w(SIDEBAR_WIDTH)
            .h_full()
            .flex_shrink_0()
            .bg(cx.palette().sidebar)
            .border_r_1()
            .border_color(cx.palette().border)
            .on_mouse_move(cx.listener(Self::on_sidebar_mouse_move))
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if !hovered {
                    view.search_dwell = None;
                    view.set_search_hovered(false, cx);
                }
            }))
            .child(
                canvas(move |bounds, _, _| top.set(bounds.top()), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                v_flex()
                    .id("conversations")
                    .flex_1()
                    .min_h_0()
                    .p(ROW_INSET)
                    .pt(ROW_INSET + room)
                    .overflow_y_scrollbar()
                    .children(rows)
                    .children(empty),
            )
            .child(self.render_status(cx))
            .children(search)
            .test_support()
            .into_any_element()
    }

    fn render_conversation(
        &self,
        summary: &ConversationSummary,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = summary.id;
        let unread = summary.unread > 0;
        let typing = self.chat.is_typing(id);
        let age = if typing {
            "typing…".into()
        } else if summary.state == ChatState::Request {
            "request".into()
        } else if summary.state == ChatState::Blocked {
            "blocked".into()
        } else {
            summary
                .last_activity
                .map(|at| self.chat.clock().age(at))
                .unwrap_or_default()
        };
        let layout = &Settings::get(cx).layout;
        let avatar = layout.avatars.then(|| {
            let palette = cx.palette();
            let color = match summary.peer {
                Peer::Contact(peer) => palette.nick(peer),
                Peer::Group(group) => palette.nick_for(group.as_bytes()),
            };
            let badge = unread.then(|| {
                div()
                    .id("unread")
                    .absolute()
                    .top(px(-2.))
                    .right(px(-2.))
                    .size(px(8.))
                    .rounded_full()
                    .bg(palette.accent)
                    .border_1()
                    .border_color(palette.sidebar)
                    .test_support()
            });
            div()
                .relative()
                .flex_none()
                .child(avatar(&title(summary), color, px(20.), cx))
                .children(badge)
        });
        // Without avatars, unread shows in a column of its own.
        let dot = avatar.is_none().then(|| {
            div()
                .flex_none()
                .w(rems(0.75))
                .text_color(cx.palette().accent)
                .child(if unread { "●" } else { "" })
        });
        let bar = selected.then(|| {
            div()
                .absolute()
                .left_0()
                .top(px(6.))
                .bottom(px(6.))
                .w(ROW_BAR)
                .rounded_full()
                .bg(cx.palette().accent)
        });
        let hover = cx.theme().tokens.list_hover;
        div()
            .id(("conversation", id.get() as u64))
            .relative()
            .flex()
            .items_center()
            .px_3()
            .py(Spacing::for_density(layout.density).chat)
            .rounded(ROW_RADIUS)
            .text_base()
            .text_color(cx.palette().text)
            .hover(move |this| this.bg(hover))
            .on_click(cx.listener(move |view, _, window, cx| view.open(id, window, cx)))
            .children(bar)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .font_family(cx.theme().mono_font_family.clone())
                    .children(dot)
                    .children(avatar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(unread || selected, |this| {
                                this.font_weight(gpui_kit::FontWeight::BOLD)
                            })
                            .when(selected, |this| this.text_color(cx.palette().accent))
                            .child(title(summary)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if typing || summary.state == ChatState::Request {
                                cx.palette().accent
                            } else {
                                cx.palette().text_muted
                            })
                            .child(age),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    /// The connection's dot and its color.
    fn status_dot(&self, cx: &App) -> (&'static str, Hsla) {
        match self.chat.connection() {
            Connection::Connecting | Connection::Syncing => ("○", cx.palette().text_muted),
            Connection::Online => ("●", cx.palette().success),
            Connection::Offline { .. } => ("●", cx.palette().danger),
        }
    }

    /// The last storage failure, if any, above the connection.
    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let error = self.chat.storage_error().map(|error| {
            h_flex()
                .id("storage-error")
                .gap_2()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(cx.palette().border)
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .text_color(cx.palette().danger)
                .cursor_pointer()
                .child(div().flex_none().child("⚠"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("local data: {error}")),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(cx.palette().action)
                        .child("dismiss"),
                )
                .tooltip(storage_error_tooltip(error))
                .on_click(cx.listener(|view, _, _, cx| view.dismiss_storage_error(cx)))
                .test_support()
        });
        v_flex()
            .children(error)
            .child(self.render_connection(cx))
            .into_any_element()
    }

    fn dismiss_storage_error(&mut self, cx: &mut Context<Self>) {
        self.chat.dismiss_storage_error();
        cx.notify();
    }

    /// The connection, then the new chat and settings buttons.
    fn render_connection(&self, cx: &mut Context<Self>) -> AnyElement {
        let (dot, color) = self.status_dot(cx);
        let text = self.chat.connection_label(self.chat.clock().now());
        let offline = matches!(self.chat.connection(), Connection::Offline { .. });
        let overlay = self.chat.overlay();
        h_flex()
            .gap_1()
            .pl_3()
            .pr_2()
            .py_1()
            .border_t_1()
            .border_color(cx.palette().border)
            .child(
                h_flex()
                    .id("connection")
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.palette().text_muted)
                    .child(div().text_color(color).child(dot))
                    .child(div().truncate().child(text))
                    .when(offline, |this| {
                        this.cursor_pointer().on_click(
                            cx.listener(|view, _, _, _| view.core.send(Command::Reconnect)),
                        )
                    })
                    .test_support(),
            )
            .child(
                icon_button(
                    "new-chat-button",
                    IconName::SquarePen,
                    "New chat",
                    &NewChat,
                    overlay == Some(Overlay::NewChat),
                    cx,
                )
                .on_click(
                    cx.listener(|view, _, window, cx| view.start_new_chat(&NewChat, window, cx)),
                )
                .test_support(),
            )
            .child(
                icon_button(
                    "settings-button",
                    IconName::Settings,
                    "Settings",
                    &OpenSettings,
                    overlay == Some(Overlay::Settings),
                    cx,
                )
                .on_click(
                    cx.listener(|view, _, window, cx| {
                        view.open_settings(&OpenSettings, window, cx)
                    }),
                )
                .test_support(),
            )
            .into_any_element()
    }

    /// In compact mode, the header stands in for the chat list: unread
    /// chats elsewhere, and the connection unless online.
    pub(super) fn render_compact_status(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let palette = cx.palette();
        let mut items = Vec::new();
        if !matches!(self.chat.connection(), Connection::Online) {
            let (dot, color) = self.status_dot(cx);
            let offline = matches!(self.chat.connection(), Connection::Offline { .. });
            items.push(
                h_flex()
                    .id("header-connection")
                    .flex_none()
                    .ml_3()
                    .gap_1()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(div().text_color(color).child(dot))
                    .child(self.chat.connection_label(self.chat.clock().now()))
                    .when(offline, |this| {
                        this.cursor_pointer().on_click(
                            cx.listener(|view, _, _, _| view.core.send(Command::Reconnect)),
                        )
                    })
                    .test_support()
                    .into_any_element(),
            );
        }
        if let Some(error) = self.chat.storage_error() {
            items.push(
                div()
                    .id("header-storage-error")
                    .flex_none()
                    .ml_3()
                    .text_xs()
                    .text_color(palette.danger)
                    .cursor_pointer()
                    .child("⚠")
                    .tooltip(storage_error_tooltip(error))
                    .on_click(cx.listener(|view, _, _, cx| view.dismiss_storage_error(cx)))
                    .test_support()
                    .into_any_element(),
            );
        }
        let unread = self.chat.unread_elsewhere();
        if unread > 0 {
            items.push(
                div()
                    .id("unread-elsewhere")
                    .flex_none()
                    .ml_3()
                    .text_xs()
                    .text_color(palette.accent)
                    .cursor_pointer()
                    .child(format!("● {unread}"))
                    .on_click(cx.listener(|view, _, window, cx| view.open_palette(window, cx)))
                    .test_support()
                    .into_any_element(),
            );
        }
        items
    }

    /// The chat list, sliding out to the left as the window narrows.
    pub(super) fn render_sidebar_slot(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The first frame shows the layout as is.
        let slide = if self.drawn {
            SIDEBAR_SLIDE
        } else {
            Duration::ZERO
        };
        self.drawn = true;
        let presence = Presence::new("sidebar-slide", self.layout.shows_chat_list())
            .transition(Transition::new(slide).easing(drawer_easing()))
            .sample(window, cx);
        if !presence.should_render() {
            return None;
        }
        let shown = SIDEBAR_WIDTH * presence.progress;
        Some(
            div()
                .id("sidebar-slot")
                .flex_none()
                .h_full()
                .w(shown)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(SIDEBAR_WIDTH)
                        .ml(shown - SIDEBAR_WIDTH)
                        .child(self.list_part.clone().cached(full_size())),
                )
                .test_support()
                .into_any_element(),
        )
    }
}

/// What a storage failure means, for its tooltip.
fn storage_error_tooltip(
    error: &str,
) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView + 'static {
    let text = SharedString::from(format!(
        "Copiale couldn't read or save its local data ({error}). Something may not have been \
         saved. Click to dismiss."
    ));
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

/// A round badge with a name's initials.
fn avatar(name: &str, color: Hsla, size: Pixels, cx: &App) -> gpui_kit::Div {
    div()
        .flex_none()
        .size(size)
        .rounded_full()
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(size * 0.45)
        .font_weight(gpui_kit::FontWeight::BOLD)
        .text_color(cx.palette().accent_text)
        .child(initials(name))
}

/// The first letter or digit of up to two words, upper case.
fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// Fast start, long gentle settle, like iOS sheets.
fn drawer_easing() -> Easing {
    Easing::cubic_bezier(0.32, 0.72, 0., 1.).expect("valid curve")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_take_the_first_letter_of_two_words() {
        assert_eq!(initials("alice"), "A");
        assert_eq!(initials("Bob van Dijk"), "BV");
        assert_eq!(initials("+1 555 0100"), "15");
        assert_eq!(initials("(Émile) Zola"), "ÉZ");
        assert_eq!(initials(""), "");
    }
}
