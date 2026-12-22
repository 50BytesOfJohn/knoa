//! The Products page, with one selectable row per saved offer.

mod actions;
mod model;

use crate::{
    i18n::t,
    ui::{
        components::{icon, site_mark, tip},
        main::{MainView, bookmark_menu::with_bookmark_menu, masonry::Placed},
        theme::{CARD_RADIUS, Theme},
    },
};
use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, ObjectFit, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};
use knoa_core::Bookmark;
use knoa_store::ProductMatch;
pub(super) use model::{Offer, layout};
pub(super) const BAR: f32 = 52.;

impl MainView {
    pub(super) fn product_offer(
        &self,
        bookmark: &Bookmark,
        placed: &Placed,
        cx: &mut Context<'_, MainView>,
    ) -> Div {
        let theme = Theme::get(cx).clone();
        let id = bookmark.id;
        let offer = self.layout.offers[placed.index];
        let selected = self.selected == Some(id);
        let hover = theme.hover;
        let row = div()
            .id(("offer", id.0 as usize))
            .h(px(model::ROW))
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .bg(if selected {
                theme.selected_row()
            } else {
                theme.panel
            })
            .when(offer.last, |s| s.rounded_b(CARD_RADIUS))
            .border_t_1()
            .border_color(theme.hairline)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(
                cx.listener(move |this, event, window, cx| this.click_card(id, event, window, cx)),
            )
            .on_aux_click(
                cx.listener(move |this, event, window, cx| this.click_card(id, event, window, cx)),
            )
            .child(picture(bookmark, &theme))
            .child(description(bookmark, cx))
            .when(placed.width > 550., |row| {
                let products = self.library.read(cx).products();
                let reason = products
                    .matches(id)
                    .map(|(_, m)| m)
                    .min_by_key(|m| match m {
                        ProductMatch::Manual => 0,
                        ProductMatch::Barcode => 1,
                        ProductMatch::Possible => 2,
                    });
                row.when_some(reason, |s, m| {
                    s.child(div().text_xs().text_color(theme.muted).child(match m {
                        ProductMatch::Manual => t!("products-manual"),
                        ProductMatch::Barcode => t!("detail-barcode"),
                        ProductMatch::Possible => t!("detail-possible"),
                    }))
                })
            })
            .child(
                self.offer_price(bookmark, offer, cx)
                    .id(("offer-price", id.0 as usize))
                    .tooltip(tip(t!("detail-saved-price"), None, &theme)),
            )
            .child(self.offer_actions(id, cx));
        div()
            .absolute()
            .top(px(placed.y))
            .left_0()
            .w(px(placed.width))
            .when_some(offer.heading, |s, (index, count)| {
                s.child(heading(&self.layout.results[index], count, &theme))
            })
            .child(with_bookmark_menu(row, id, cx))
    }

    fn offer_price(&self, bookmark: &Bookmark, offer: Offer, cx: &Context<'_, MainView>) -> Div {
        let theme = Theme::get(cx);
        let price = self
            .library
            .read(cx)
            .products()
            .listing(bookmark.id)
            .and_then(|item| item.price.as_ref());
        let Some(price) = price else {
            return div()
                .text_xs()
                .text_color(theme.muted)
                .child(t!("products-unknown"));
        };
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_0p5()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if offer.lowest {
                theme.accent
            } else {
                theme.text
            })
            .child(price.to_string())
            .when(offer.lowest, |s| {
                s.child(div().text_xs().child(t!("products-lowest")))
            })
    }
}

fn heading(bookmark: &Bookmark, count: usize, theme: &Theme) -> Div {
    div()
        .h(px(model::HEADER))
        .rounded_t(CARD_RADIUS)
        .bg(theme.panel)
        .px_4()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(theme.text)
                .font_weight(FontWeight::SEMIBOLD)
                .child(bookmark.title.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted)
                .child(format!("{} · {count}", t!("products-offers"))),
        )
}

fn picture(bookmark: &Bookmark, theme: &Theme) -> Div {
    let frame = div()
        .size(px(44.))
        .flex_none()
        .rounded_md()
        .overflow_hidden()
        .bg(theme.soft);
    if let Some(image) = &bookmark.image {
        frame.child(
            img(image.path.clone())
                .size_full()
                .object_fit(ObjectFit::Cover),
        )
    } else {
        frame.flex().items_center().justify_center().child(icon(
            "shopping-bag",
            px(19.),
            theme.muted,
        ))
    }
}

fn description(bookmark: &Bookmark, cx: &Context<'_, MainView>) -> Div {
    let theme = Theme::get(cx);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(site_mark(&bookmark.site, px(14.), cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text)
                        .text_sm()
                        .child(bookmark.site.clone()),
                ),
        )
        .child(
            div()
                .text_xs()
                .truncate()
                .text_color(theme.muted)
                .child(bookmark.title.clone()),
        )
}
