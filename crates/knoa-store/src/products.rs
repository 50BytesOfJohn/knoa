//! Saved offers and their workspace-wide product groups.

mod decisions;
mod groups;
mod identity;
#[cfg(test)]
mod tests;

use std::{collections::HashMap, fmt};

use knoa_core::{BookmarkId, Fields, Kind, Query, WorkspaceId};
use rusqlite::params_from_iter;

use crate::{Result, Store, search::Filter};
use groups::Groups;
use identity::{gtin, product_name};

#[derive(Default)]
pub struct Products {
    listings: HashMap<BookmarkId, Listing>,
    groups: Groups,
}

pub struct Listing {
    pub id: BookmarkId,
    pub site: String,
    pub url: String,
    pub title: String,
    pub price: Option<Price>,
    barcode: Option<String>,
    name: Option<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    Manual,
    Barcode,
    Possible,
}

#[derive(PartialEq, PartialOrd)]
pub struct Price {
    pub currency: String,
    pub amount: f64,
}

impl Price {
    fn from_fields(fields: &Fields) -> Option<Price> {
        let amount = fields.get("price")?.as_f64()?;
        let currency = fields.get("currency")?.as_str()?.trim();
        (amount >= 0. && currency.len() == 3 && currency.bytes().all(|c| c.is_ascii_alphabetic()))
            .then(|| Price {
                amount,
                currency: currency.to_ascii_uppercase(),
            })
    }
}

impl fmt::Display for Price {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.amount, self.currency)
    }
}

impl Store {
    pub fn products(&self, workspace: WorkspaceId) -> Result<Products> {
        let query = Query {
            workspace: Some(workspace),
            kind: Some(Kind::Product),
            ..Query::default()
        };
        let filter = Filter::new(&query, &[]);
        let sql = format!(
            "SELECT b.id, b.site, b.url, b.title, b.fields {} ORDER BY b.sync_id,b.id",
            filter.sql
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut rows = stmt.query(params_from_iter(&filter.params))?;
        let mut listings = HashMap::new();
        let mut order = Vec::new();
        while let Some(row) = rows.next()? {
            let id = BookmarkId(row.get(0)?);
            let site: String = row.get(1)?;
            let title: String = row.get(3)?;
            let fields: Fields = serde_json::from_str(&row.get::<_, String>(4)?)?;
            let barcode = fields.get("gtin").and_then(|v| gtin(v.as_str()?));
            let name = product_name(&fields, &title, &site);
            order.push(id);
            listings.insert(
                id,
                Listing {
                    id,
                    site,
                    url: row.get(2)?,
                    title,
                    price: Price::from_fields(&fields),
                    barcode,
                    name,
                },
            );
        }
        let groups = Groups::build(&listings, &order, self.product_decisions(workspace)?);
        Ok(Products { listings, groups })
    }
}

impl Products {
    pub fn group_count(&self) -> usize {
        self.groups.count()
    }

    pub fn listing(&self, id: BookmarkId) -> Option<&Listing> {
        self.listings.get(&id)
    }

    pub fn group(&self, id: BookmarkId) -> &[BookmarkId] {
        self.groups.members(id)
    }

    pub fn matches(&self, id: BookmarkId) -> impl Iterator<Item = (&Listing, Match)> {
        self.group(id)
            .iter()
            .copied()
            .filter(move |&other| other != id)
            .map(move |other| {
                let item = &self.listings[&other];
                let reason = if self.groups.manual(id, other) {
                    Match::Manual
                } else if item.barcode.is_some() && self.listings[&id].barcode == item.barcode {
                    Match::Barcode
                } else {
                    Match::Possible
                };
                (item, reason)
            })
    }
}
