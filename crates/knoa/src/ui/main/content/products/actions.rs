//! Pick two offers across searches, or remove one from its current group.

use super::BAR;
use crate::{
    i18n::t,
    ui::{
        components::{Tone, button, icon, tip},
        main::{MainView, content::cards_top},
        theme::Theme,
    },
};
use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use knoa_core::BookmarkId;

impl MainView {
    pub(in crate::ui::main::content) fn product_bar(&self, cx: &Context<'_, MainView>) -> Div {
        let theme = Theme::get(cx);
        let source = self
            .linking_product
            .and_then(|id| self.library.read(cx).products().listing(id));
        let bar = div()
            .absolute()
            .top(px(cards_top()))
            .left_0()
            .right_0()
            .h(px(BAR - 6.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .bg(theme.panel)
            .rounded_lg()
            .text_sm()
            .text_color(theme.text);
        if let Some(source) = source {
            bar.child(icon("link", px(16.), theme.accent))
                .child(div().flex_1().min_w_0().truncate().child(format!(
                    "{} {} · {}",
                    t!("products-choose"),
                    source.site,
                    source.title
                )))
                .child(
                    button("cancel-link", t!("main-cancel"), Tone::Soft, cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.linking_product = None;
                            cx.notify();
                        },
                    )),
                )
        } else {
            let count = self
                .layout
                .offers
                .iter()
                .filter(|o| o.heading.is_some())
                .count();
            bar.child(icon("shopping-bag", px(17.), theme.accent))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{} · {count}", t!("kind-product-plural"))),
                )
                .child(div().flex_1())
                .child(div().text_xs().text_color(theme.muted).child(format!(
                    "{} · {}",
                    t!("products-saved"),
                    self.layout.layout.cards.len()
                )))
        }
    }

    pub(super) fn offer_actions(&self, id: BookmarkId, cx: &Context<'_, MainView>) -> Div {
        let theme = Theme::get(cx);
        let group = self.library.read(cx).products().group(id);
        let actions = div().flex().items_center().gap_1().pr(
            if group.len() == 1 && self.linking_product.is_none() {
                px(34.)
            } else {
                px(0.)
            },
        );
        if let Some(source) = self.linking_product {
            if source == id {
                return actions.child(icon("link", px(16.), theme.accent));
            }
            return actions.child(
                button(
                    ("join", id.0 as usize),
                    t!("products-here"),
                    Tone::Primary,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.join_offers(source, id, cx);
                })),
            );
        }
        let hover = theme.soft;
        actions
            .child(
                button(
                    ("link", id.0 as usize),
                    t!("products-link"),
                    Tone::Ghost,
                    cx,
                )
                .child(icon("link", px(14.), theme.muted))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.cards_focus.focus(window, cx);
                    this.linking_product = Some(id);
                    cx.notify();
                })),
            )
            .when(group.len() > 1, |s| {
                s.child(
                    div()
                        .id(("separate", id.0 as usize))
                        .p_2()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .tooltip(tip(t!("products-separate"), None, theme))
                        .child(icon("x", px(14.), theme.muted))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.separate_offer(id, cx);
                        })),
                )
            })
    }

    fn join_offers(&mut self, source: BookmarkId, id: BookmarkId, cx: &mut Context<'_, MainView>) {
        self.linking_product = None;
        self.library.update(cx, |library, cx| {
            let workspace = library.workspace_id();
            library.change(cx, move |store| store.link_products(workspace, source, id));
        });
        cx.notify();
    }

    fn separate_offer(&mut self, id: BookmarkId, cx: &mut Context<'_, MainView>) {
        self.library.update(cx, |library, cx| {
            let workspace = library.workspace_id();
            let members = library.products().group(id).to_vec();
            library.change(cx, move |store| {
                store.separate_product(workspace, id, &members)
            });
        });
    }
}
