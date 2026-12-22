//! schema.org JSON-LD: compacted for the prompt, and read directly for exact fields.

mod event;

use knoa_core::{Fields, Kind};
use serde_json::{Map, Value};

/// Keys that add size but nothing the AI needs.
const DROPPED: &[&str] = &[
    "@context",
    "review",
    "comment",
    "potentialAction",
    "breadcrumb",
    "image",
    "logo",
    "thumbnailUrl",
    "url",
    "sameAs",
    "mainEntityOfPage",
    "publisher",
    "isPartOf",
    "interactionStatistic",
    "associatedMedia",
    "recipeInstructions",
    "offers",
];

/// The page's JSON-LD items, flattened out of `@graph` and stripped of bulky keys.
pub fn compact(items: &[Value]) -> Vec<Value> {
    items
        .iter()
        .flat_map(flatten)
        .map(|item| {
            let mut compact = strip(&item);
            if has_type(&item, "Product")
                && let Some((price, currency)) = offer(&item)
            {
                compact["offers"] = serde_json::json!({"price": price, "priceCurrency": currency});
            }
            compact
        })
        .filter(|item| !item.as_object().is_some_and(Map::is_empty))
        .collect()
}

/// The still a `VideoObject` names, read from the raw items since `compact` drops images.
pub fn video_thumbnail(items: &[Value]) -> Option<String> {
    items
        .iter()
        .flat_map(flatten)
        .filter(|item| has_type(item, "VideoObject"))
        .find_map(|video| {
            ["thumbnailUrl", "image"]
                .iter()
                .find_map(|key| image_url(video.get(key)?))
        })
}

/// A URL given as a string, a list, or an `ImageObject`.
fn image_url(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Array(items) => items.iter().find_map(image_url),
        Value::Object(map) => ["url", "contentUrl"]
            .iter()
            .find_map(|key| image_url(map.get(*key)?)),
        _ => None,
    }
}

fn flatten(item: &Value) -> Vec<Value> {
    match item {
        Value::Array(items) => items.iter().flat_map(flatten).collect(),
        Value::Object(map) => match map.get("@graph") {
            Some(graph) => flatten(graph),
            None => vec![item.clone()],
        },
        _ => Vec::new(),
    }
}

fn strip(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !DROPPED.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), strip(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().take(8).map(strip).collect()),
        Value::String(s) if s.len() > 500 => Value::from(s.chars().take(500).collect::<String>()),
        other => other.clone(),
    }
}

/// A kind and exact fields from the most specific item on the page, or the page's
/// `mainEntity`. Pages embed generic items (a recipe page carries a `VideoObject` for its
/// how-to clip), so a recipe, movie or product wins over a video, and an event over
/// anything: its ticket page lists the venue as a place and the tickets as products.
pub fn structured(items: &[Value]) -> Option<(Kind, Fields)> {
    let (kind, item) = items
        .iter()
        .flat_map(|item| std::iter::once(item).chain(main_entities(item)))
        .filter_map(|item| Some((kind_of_item(item)?, item)))
        .min_by_key(|(kind, _)| specificity(*kind))?;
    let fields = match kind {
        Kind::Event => event::fields(item),
        _ => fields_for(kind, item),
    };
    Some((kind, fields))
}

/// Lower is more specific.
fn specificity(kind: Kind) -> u8 {
    match kind {
        Kind::Event => 0,
        Kind::Video => 2,
        _ => 1,
    }
}

fn main_entities(item: &Value) -> &[Value] {
    match item.get("mainEntity") {
        Some(Value::Array(entities)) => entities,
        Some(entity) => std::slice::from_ref(entity),
        None => &[],
    }
}

/// The most specific kind among the item's types, which JSON-LD leaves unordered.
fn kind_of_item(item: &Value) -> Option<Kind> {
    types(item)
        .filter_map(kind_of)
        .min_by_key(|kind| specificity(*kind))
}

fn kind_of(schema_type: &str) -> Option<Kind> {
    Some(match schema_type {
        "Movie" | "TVSeries" => Kind::Movie,
        "Recipe" => Kind::Recipe,
        "VideoObject" => Kind::Video,
        "Book" => Kind::Book,
        "Product" | "ProductGroup" => Kind::Product,
        "PodcastEpisode" | "PodcastSeries" => Kind::Podcast,
        "SoftwareApplication" | "WebApplication" | "MobileApplication" => Kind::App,
        "Restaurant" | "LocalBusiness" | "Place" | "Hotel" | "Museum" | "TouristAttraction" => {
            Kind::Place
        }
        t if event::TYPES.contains(&t) => Kind::Event,
        _ => return None,
    })
}

fn types(item: &Value) -> impl Iterator<Item = &str> {
    let types = match item.get("@type") {
        Some(Value::Array(types)) => types.as_slice(),
        Some(single) => std::slice::from_ref(single),
        None => &[],
    };
    types.iter().filter_map(Value::as_str)
}

fn has_type(item: &Value, schema_type: &str) -> bool {
    types(item).any(|t| t == schema_type)
}

// Never combine the price of one variant with the currency of another.
fn offer(item: &Value) -> Option<(f64, String)> {
    let offer = match item.get("offers")? {
        Value::Array(items) => match items.as_slice() {
            [only] => only,
            _ => return None,
        },
        single => single,
    };
    let price = offer.get("price")?;
    let amount = match price {
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => price.as_f64()?,
    };
    let currency = offer.get("priceCurrency")?.as_str()?.trim();
    (amount.is_finite()
        && amount >= 0.
        && currency.len() == 3
        && currency.bytes().all(|c| c.is_ascii_alphabetic()))
    .then(|| (amount, currency.to_ascii_uppercase()))
}

fn fields_for(kind: Kind, item: &Value) -> Fields {
    let pairs: &[(&str, &str)] = match kind {
        Kind::Movie => &[
            ("year", "datePublished"),
            ("runtime", "duration"),
            ("director", "director"),
            ("cast", "actor"),
            ("genre", "genre"),
        ],
        Kind::Recipe => &[
            ("total_time", "totalTime"),
            ("cuisine", "recipeCuisine"),
            ("servings", "recipeYield"),
        ],
        Kind::Video => &[("duration", "duration"), ("published", "uploadDate")],
        Kind::Book => &[("author", "author"), ("pages", "numberOfPages")],
        Kind::Product => &[
            ("brand", "brand"),
            ("gtin", "gtin"),
            ("gtin", "gtin8"),
            ("gtin", "gtin12"),
            ("gtin", "gtin13"),
            ("gtin", "gtin14"),
        ],
        Kind::Podcast => &[("duration", "duration"), ("published", "datePublished")],
        Kind::Place => &[
            ("city", "address.addressLocality"),
            ("country", "address.addressCountry"),
            ("address", "address.streetAddress"),
        ],
        _ => &[],
    };
    let mut fields = Fields::new();
    for (field, key) in pairs {
        let Some(def) = kind.field(field) else {
            continue;
        };
        let Some(raw) = lookup(item, key) else {
            continue;
        };
        let raw = names(raw);
        // `datePublished` → year for movies.
        let raw = if *field == "year" {
            Value::from(raw.as_str().and_then(|d| d.get(..4)).unwrap_or_default())
        } else {
            raw
        };
        if let Some(value) = def.coerce(&raw) {
            fields.insert((*field).to_owned(), value);
        }
    }
    if kind == Kind::Product
        && let Some((price, currency)) = offer(item)
    {
        fields.insert("price".into(), Value::from(price));
        fields.insert("currency".into(), Value::from(currency));
    }
    fields
}

fn lookup<'a>(item: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(item, |value, key| value.get(key))
}

/// People and organizations come as `{"@type": "Person", "name": ...}`; keep the names.
fn names(value: &Value) -> Value {
    match value {
        Value::Object(map) => map.get("name").cloned().unwrap_or(Value::Null),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(names)
                .filter(|v| !v.is_null())
                .take(5)
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn product_barcode_keeps_leading_zeros_and_ignores_shop_sku() {
        let items = [
            json!({"@type":"Product","brand":{"name":"Sony"},"gtin12":"036000291452","sku":"12345678"}),
        ];
        let (_, fields) = structured(&compact(&items)).unwrap();
        assert_eq!(
            Value::Object(fields),
            json!({"brand":"Sony","gtin":"036000291452"})
        );
    }

    #[test]
    fn single_offer_preserves_a_price_and_currency_together() {
        let single = json!({"price":"249.95","priceCurrency":"eur"});
        for offers in [single.clone(), json!([single])] {
            let item = json!({"@type":"Product","offers":offers});
            let (_, fields) = structured(&compact(&[item])).unwrap();
            assert_eq!(
                Value::Object(fields),
                json!({"price":249.95,"currency":"EUR"})
            );
        }
        let item = json!({"@type":"Product","offers":[single,{"price":45,"priceCurrency":"USD"}]});
        assert!(structured(&compact(&[item])).unwrap().1.is_empty());
    }

    #[test]
    fn movie_fields_come_from_json_ld() {
        let items = [
            json!({"@graph": [{"@type": "Movie", "name": "The Third Man", "datePublished": "1949-09-02",
            "duration": "PT1H44M", "director": [{"@type": "Person", "name": "Carol Reed"}], "image": "x.jpg"}]}),
        ];
        let (kind, fields) = structured(&compact(&items)).unwrap();
        assert_eq!(kind, Kind::Movie);
        assert_eq!(
            Value::Object(fields),
            json!({"year": 1949, "runtime": 104, "director": ["Carol Reed"]})
        );
    }

    #[test]
    fn a_ticket_page_is_its_event_not_its_venue_or_tickets() {
        let items = [
            json!({"@context": "https://schema.org", "@type": "Place", "name": "Paradiso",
                "address": {"@type": "PostalAddress", "addressLocality": "Amsterdam"}}),
            json!({"@context": "https://schema.org", "@type": "Product", "name": "General admission",
                "offers": {"@type": "Offer", "price": "35.00", "priceCurrency": "EUR"}}),
            json!({"@context": "https://schema.org", "@type": "MusicEvent",
                "name": "Low Tide: Live at Paradiso",
                "startDate": "2026-12-05T19:30:00+01:00", "endDate": "2026-12-05T23:00:00+01:00",
                "eventAttendanceMode": "https://schema.org/MixedEventAttendanceMode",
                "location": [
                    {"@type": "VirtualLocation", "url": "https://stream.example/low-tide"},
                    {"@type": "Place", "name": "Paradiso", "address": {"@type": "PostalAddress",
                        "streetAddress": "Weteringschans 6", "addressLocality": "Amsterdam",
                        "addressCountry": {"@type": "Country", "name": "Netherlands"}}}
                ],
                "organizer": [{"@type": "Organization", "name": "Mojo"},
                    {"@type": "Organization", "name": "Paradiso"}],
                "offers": [{"@type": "Offer", "price": "35.00"}]}),
        ];
        let (kind, fields) = structured(&compact(&items)).unwrap();
        assert_eq!(kind, Kind::Event);
        assert_eq!(
            Value::Object(fields),
            json!({"starts": "2026-12-05T19:30+01:00", "ends": "2026-12-05T23:00+01:00",
                "venue": "Paradiso", "city": "Amsterdam", "country": "Netherlands",
                "organizer": "Mojo, Paradiso", "attendance": "hybrid"})
        );
    }

    #[test]
    fn the_main_entity_is_the_event_whatever_order_its_types_come_in() {
        let items = [
            json!({"@type": "WebPage", "mainEntity":
                {"@type": ["Thing", "MusicEvent"], "startDate": "2026-12-05"}}),
            json!({"@type": "Product", "name": "Admission ticket"}),
        ];
        let (kind, fields) = structured(&compact(&items)).unwrap();
        assert_eq!(kind, Kind::Event);
        assert_eq!(Value::Object(fields), json!({"starts": "2026-12-05"}));
    }

    #[test]
    fn event_dates_and_venues_given_as_lists_are_read() {
        let items = [
            json!({"@type": "Event", "startDate": ["2026-12-05T19:00+01:00"],
            "location": ["", {"@type": ["Thing", "VirtualLocation"]}, "Paradiso"]}),
        ];
        let (_, fields) = structured(&compact(&items)).unwrap();
        assert_eq!(
            Value::Object(fields),
            json!({"starts": "2026-12-05T19:00+01:00", "venue": "Paradiso", "attendance": "online"})
        );
    }
}
