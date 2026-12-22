//! Products keep result order, with offers sorted by currency and then saved price.

use std::{cmp::Ordering, collections::HashMap};

use crate::ui::main::masonry::{Layout, Placed};
use knoa_core::Bookmark;
use knoa_store::{Price, Products};

pub(super) const HEADER: f32 = 44.;
pub(super) const ROW: f32 = 68.;

#[derive(Default, Clone, Copy)]
pub(crate) struct Offer {
    pub heading: Option<(usize, usize)>,
    pub lowest: bool,
    pub last: bool,
}

pub(in crate::ui::main::content) fn layout(
    results: &[Bookmark],
    products: &Products,
    width: f32,
    top: f32,
) -> (Layout, Vec<Offer>) {
    let mut groups = Vec::<Vec<usize>>::new();
    let mut positions = HashMap::new();
    for (index, item) in results.iter().enumerate() {
        let Some(key) = products.group(item.id).first() else {
            continue;
        };
        let position = *positions.entry(*key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[position].push(index);
    }
    let mut layout = Layout {
        height: top,
        ..Default::default()
    };
    let mut offers = vec![Offer::default(); results.len()];
    let price = |i: usize| products.listing(results[i].id)?.price.as_ref();
    for mut group in groups {
        let title = group[0];
        compare(&mut group, price, &mut offers);
        offers[group[0]].heading = Some((title, group.len()));
        for (n, &index) in group.iter().enumerate() {
            let height = ROW + if n == 0 { HEADER } else { 0. };
            offers[index].last = n + 1 == group.len();
            layout.cards.push(Placed {
                index,
                x: 0.,
                y: layout.height,
                width,
                height,
            });
            layout.height += height;
        }
        layout.height += 16.;
    }
    (layout, offers)
}

fn compare<'a>(
    group: &mut [usize],
    price: impl Fn(usize) -> Option<&'a Price>,
    offers: &mut [Offer],
) {
    group.sort_by(|&a, &b| match (price(a), price(b)) {
        (Some(x), Some(y)) => x
            .currency
            .cmp(&y.currency)
            .then_with(|| x.amount.total_cmp(&y.amount)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        _ => Ordering::Equal,
    });
    for currency in
        group.chunk_by(|&a, &b| price(a).map(|p| &p.currency) == price(b).map(|p| &p.currency))
    {
        if let [first, .., last] = currency
            && price(*first) < price(*last)
        {
            for &index in currency.iter().take_while(|&&i| price(i) == price(*first)) {
                offers[index].lowest = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_comparable_prices_compete_and_ties_share_the_lowest_price() {
        let saved = |amount, currency: &str| {
            Some(Price {
                amount,
                currency: currency.into(),
            })
        };
        let prices = [
            None,
            saved(5., "USD"),
            saved(10., "EUR"),
            saved(8., "EUR"),
            saved(8., "EUR"),
        ];
        let mut order = [0, 1, 2, 3, 4];
        let mut offers = [Offer::default(); 5];
        compare(&mut order, |i| prices[i].as_ref(), &mut offers);
        assert_eq!(order, [3, 4, 2, 1, 0]);
        assert_eq!(offers.map(|o| o.lowest), [false, false, false, true, true]);
    }
}
