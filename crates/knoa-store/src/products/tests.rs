//! Product grouping and local corrections.

use knoa_core::Ink;
use rusqlite::params;
use serde_json::json;

use super::*;

#[test]
fn barcodes_outweigh_titles_but_never_cross_workspace_or_visibility_boundaries() -> Result<()> {
    let mut store = Store::open_in_memory()?;
    let other = store.create_workspace("Work", Ink::nth(1))?;
    let name = "Sony WH-1000XM5 Black";
    let code = "4006381333931";
    for (id, site, title, gtin) in [
        (1, "one", name, code),
        (2, "two", "Noise Cancelling Headphones", "04006381333931"),
        (3, "three", "WH 1000XM5 black | three.example", ""),
        (4, "four", name, "036000291452"),
        (5, "five", "Sony WH-1000XM5 Silver", ""),
        (6, "one", name, code),
        (7, "seven", name, code),
        (8, "eight", name, code),
        (9, "nine", name, code),
        (10, "ten", "Invalid checksum", "4006381333932"),
        (11, "eleven", "Another title", "4006381333932"),
    ] {
        let workspace = if id == 7 { other.0 } else { 1 };
        let fields = json!({"brand":"Sony","gtin":gtin,"price":249.5,"currency":"eur"});
        store.conn.execute(
            "INSERT INTO bookmarks(id,workspace_id,url,site,title,added_at,kind,fields)
                 VALUES (?1,?2,?3,?4,?5,?1,'product',?6)",
            params![
                id,
                workspace,
                format!("https://{site}.example/{id}"),
                format!("{site}.example"),
                title,
                fields.to_string()
            ],
        )?;
    }
    store.trash(BookmarkId(8), 100)?;
    store
        .conn
        .execute("UPDATE bookmarks SET set_aside='unrelated' WHERE id=9", [])?;
    let products = store.products(WorkspaceId(1))?;
    let matches: Vec<_> = products
        .matches(BookmarkId(1))
        .map(|(item, exact)| {
            (
                item.id.0,
                exact == Match::Barcode,
                item.price.as_ref().map(ToString::to_string),
            )
        })
        .collect();
    assert_eq!(
        matches,
        [
            (2, true, Some("249.5 EUR".into())),
            (3, false, Some("249.5 EUR".into()))
        ]
    );
    assert_eq!(products.matches(BookmarkId(10)).count(), 0);
    Ok(())
}

#[test]
fn separating_an_offer_survives_reopening_and_can_be_reversed() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let mut store = Store::open(&path)?;
    let workspace = WorkspaceId(1);
    let [a, b, c, d] = [1, 2, 3, 4].map(BookmarkId);
    for id in 1..=4 {
        let title = if id == 4 { "Unrelated" } else { "Sony XM5" };
        store.conn.execute(
            "INSERT INTO bookmarks(id,workspace_id,url,site,title,added_at,kind,fields)
             VALUES (?1,1,?2,?3,?4,?1,'product',?5)",
            params![
                id,
                format!("https://{id}.example/"),
                format!("{id}.example"),
                title,
                r#"{"brand":"Sony"}"#
            ],
        )?;
    }
    let products = store.products(workspace)?;
    assert_eq!(products.group(a), [a, b, c]);
    store.separate_product(workspace, a, products.group(a))?;
    store.link_products(workspace, d, a)?;
    drop(store);

    let mut store = Store::open(&path)?;
    let products = store.products(workspace)?;
    assert_eq!(products.group(b), [b, c]);
    assert_eq!(products.group(a), [a, d]);
    assert_eq!(products.matches(a).next().unwrap().1, Match::Manual);
    store.separate_product(workspace, d, products.group(d))?;
    store.link_products(workspace, b, a)?;
    let products = store.products(workspace)?;
    assert!(products.group(a).contains(&b));
    assert!(!products.group(a).contains(&d));
    store.trash(a, 100)?;
    store.delete_for_good(a)?;
    let count: i64 = store
        .conn
        .query_row("SELECT count(*) FROM product_matches", [], |row| row.get(0))?;
    assert_eq!(count, 0);
    Ok(())
}

#[test]
fn synced_decision_waits_for_both_offers_and_pending_local_rejection_wins() -> Result<()> {
    use crate::test_support::{
        WORKSPACE, WORKSPACE_KEY, applied, bookmark_row, change, linked, pushed,
    };
    use knoa_core::protocol::bookmark_id;
    let mut store = Store::open_in_memory()?;
    linked(&mut store);
    let mut ids = ["https://a.example/", "https://b.example/"]
        .map(|url| (bookmark_id(WORKSPACE_KEY, url).unwrap(), url));
    ids.sort();
    let [(a, _), (b, _)] = &ids;
    let key = format!("{a}/{b}");
    let decision = change(
        json!({"entity":"product_match","key":key,"version":2,"deleted":false,"data":{"bookmark_id":a,"other_id":b,"linked":true}}),
    );
    store.apply_remote(std::slice::from_ref(&decision), 2)?;
    for (i, (id, url)) in ids.iter().rev().enumerate() {
        let mut row = bookmark_row(id, WORKSPACE_KEY, url, url);
        row["kind"] = json!("product");
        let version = i as i64 + 3;
        store.apply_remote(
            &[change(
                json!({"entity":"bookmark","key":id,"version":version,"deleted":false,"data":row}),
            )],
            version,
        )?;
    }
    let products = store.products(WORKSPACE)?;
    assert_eq!(products.group_count(), 1);
    assert_eq!(pushed(&store), Vec::<serde_json::Value>::new());
    let id = store.search(&Query::default(), 1)?[0].id;
    store.separate_product(WORKSPACE, id, products.group(id))?;
    let out = pushed(&store);
    assert_eq!(out[0]["key"], key);
    assert_eq!(out[0]["data"]["linked"], false);
    store.apply_remote(&[decision], 5)?;
    assert_eq!(store.products(WORKSPACE)?.group_count(), 2);
    store.settle(&applied(&store))?;
    store.apply_remote(
        &[change(
            json!({"entity":"product_match","key":key,"version":6,"deleted":true}),
        )],
        6,
    )?;
    assert!(store.product_decisions(WORKSPACE)?.is_empty());
    Ok(())
}

#[test]
fn model_and_variant_match_across_languages() {
    let identity = |title: &str, model: &str| {
        let fields = serde_json::from_value(json!({"brand":"Sony","model":model})).unwrap();
        product_name(&fields, title, "shop.example")
    };
    let black = identity("Słuchawki Sony WH-1000XM5 Czarny", "WH-1000XM5 black");
    assert!(black.is_some());
    assert_eq!(black, identity("Sony WH-1000XM5 Zwart", "WH 1000XM5 Black"));
    assert_ne!(black, identity("Sony WH-1000XM5", "WH-1000XM5 silver"));
    assert_ne!(black, identity("Sony WH-1000XM5", "WH-1000XM5SA black"));
}
