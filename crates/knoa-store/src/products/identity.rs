//! Conservative matching keys from product metadata.

use knoa_core::Fields;

pub(super) fn product_name(fields: &Fields, title: &str, site: &str) -> Option<(String, String)> {
    let brand = normalize(fields.get("brand")?.as_str()?);
    if brand.is_empty() {
        return None;
    }
    let title = title.trim().to_lowercase();
    let title = title.strip_suffix(site).unwrap_or(&title);
    // The organizer keeps the selected variant alongside the manufacturer's code.
    let model = fields
        .get("model")
        .and_then(|value| value.as_str())
        .filter(|s| s.bytes().any(|b| b.is_ascii_digit()));
    let name = normalize(model.unwrap_or(title));
    let model = name
        .strip_prefix(&brand)
        .and_then(|s| s.strip_prefix(' '))
        .unwrap_or(&name);
    // Keep variant words and numbers. A brand alone or a generic noun isn't distinctive.
    if model == brand
        || model.len() < 3
        || (!model.contains(' ') && !model.contains(char::is_numeric))
    {
        return None;
    }
    Some((brand, model.to_owned()))
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '.'))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A GTIN can be zero-padded to 14 digits without changing the product.
pub(super) fn gtin(raw: &str) -> Option<String> {
    let code = raw.trim();
    if !matches!(code.len(), 8 | 12 | 13 | 14) || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let sum: u32 = code
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| u32::from(b - b'0') * if i % 2 == 0 { 1 } else { 3 })
        .sum();
    (sum > 0 && sum.is_multiple_of(10)).then(|| format!("{code:0>14}"))
}
