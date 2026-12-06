//! Assembles the Chrome & Containers workbench page from its section cards.

use rune::{El, col};

use crate::stage::page_header;
use crate::state::{StudioPageId, StudioState};

use super::chrome::chrome_card;
use super::data_views::data_views_card;
use super::forms::forms_card;
use super::panel_sidebar::panel_and_sidebar;
use super::scroll::scroll_card;
use super::split_view::split_view_card;

/// Renders the Chrome & Containers workbench page.
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;

    let header = page_header(StudioPageId::Containers, theme, state.backdrop, None);

    col()
        .key("page-containers-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(chrome_card(state))
        .child(panel_and_sidebar(state))
        .child(data_views_card(state))
        .child(split_view_card(state))
        .child(forms_card(state))
        .child(scroll_card(state))
}
