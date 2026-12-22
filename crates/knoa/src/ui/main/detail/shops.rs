//! Other saved listings for the selected product.

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use knoa_browser::Activation;
use knoa_core::Bookmark;
use knoa_store::{Listing, ProductMatch};

use super::{MainView, sections::section};
use crate::{
    i18n::t,
    ui::{
        components::{icon, site_mark, tip},
        theme::Theme,
    },
};

impl MainView {
    pub(super) fn detail_shops(
        &self,
        bookmark: &Bookmark,
        cx: &Context<'_, MainView>,
    ) -> Option<Div> {
        let library = self.library.read(cx);
        if library.workspace_id() != bookmark.workspace {
            return None;
        }
        let mut matches = library.products().matches(bookmark.id).peekable();
        matches.peek()?;
        Some(
            section(&t!("detail-shops"), Theme::get(cx))
                .children(matches.map(|(listing, exact)| shop(listing, exact, cx))),
        )
    }
}

fn shop(listing: &Listing, exact: ProductMatch, cx: &Context<'_, MainView>) -> Stateful<Div> {
    let theme = Theme::get(cx);
    let hover = theme.soft;
    let url = listing.url.clone();
    let reason = match exact {
        ProductMatch::Manual => t!("products-manual"),
        ProductMatch::Barcode => t!("detail-barcode"),
        ProductMatch::Possible => t!("detail-possible"),
    };
    let label = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_sm()
                .text_color(theme.text)
                .truncate()
                .child(listing.site.clone()),
        )
        .child(div().text_xs().text_color(theme.muted).child(reason));
    let price = listing.price.as_ref().map(|value| {
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text)
                    .child(value.to_string()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted)
                    .child(t!("detail-saved-price")),
            )
    });
    div()
        .id(("shop", listing.id.0 as usize))
        .flex()
        .items_center()
        .gap_2()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme.hairline)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(tip(listing.title.clone(), None, theme))
        .child(site_mark(&listing.site, px(18.), cx))
        .child(label)
        .children(price)
        .child(icon("arrow-up-right", px(14.), theme.muted))
        .on_click(
            cx.listener(move |this, _, _, cx| this.open_link(&url, Activation::Foreground, cx)),
        )
}
