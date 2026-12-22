//! Product groups mirror knoa-store. UUID order keeps ambiguous matches stable across devices.
import type { Bookmark, ProductMatch } from "./protocol";
import type { Library } from "./library";

export type MatchReason = "manual" | "barcode" | "possible";
export interface Offer {
	bookmark: Bookmark;
	price: { amount: number; currency: string } | null;
	barcode: string | null;
	name: string | null;
}
export interface ProductIndex {
	groups: Map<string, Offer[]>;
	byId: Map<string, Offer[]>;
	reason: (a: Offer, b: Offer) => MatchReason;
}

function barcode(raw: unknown) {
	if (typeof raw !== "string") return null;
	const code = raw.trim();
	if (!/^(?:[0-9]{8}|[0-9]{12,14})$/.test(code)) return null;
	const sum = [...code]
		.reverse()
		.reduce((s, c, i) => s + Number(c) * (i % 2 ? 3 : 1), 0);
	return sum > 0 && sum % 10 === 0 ? code.padStart(14, "0") : null;
}
function normalize(text: string) {
	return text
		.toLowerCase()
		.split(/[^\p{Alphabetic}\p{N}+.]+/u)
		.filter(Boolean)
		.join(" ");
}
function nameOf(b: Bookmark) {
	const raw = b.fields.brand;
	if (typeof raw !== "string") return null;
	const brand = normalize(raw);
	if (!brand) return null;
	const title = b.title.trim().toLowerCase();
	const code = b.fields.model;
	const name = normalize(
		typeof code === "string" && /[0-9]/u.test(code)
			? code
			: b.site && title.endsWith(b.site)
				? title.slice(0, -b.site.length)
				: title,
	);
	const model = name.startsWith(brand + " ")
		? name.slice(brand.length + 1)
		: name;
	if (
		model === brand ||
		new TextEncoder().encode(model).length < 3 ||
		!/[ \p{N}]/u.test(model)
	)
		return null;
	return brand + "/" + model;
}
function offer(bookmark: Bookmark): Offer {
	const { price, currency, gtin } = bookmark.fields;
	const code = typeof currency === "string" ? currency.trim() : "";
	return {
		bookmark,
		barcode: barcode(gtin),
		name: nameOf(bookmark),
		price:
			typeof price === "number" &&
			Number.isFinite(price) &&
			price >= 0 &&
			/^[a-zA-Z]{3}$/.test(code)
				? { amount: price, currency: code.toUpperCase() }
				: null,
	};
}
const order = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
const key = (a: string, b: string) => (a < b ? a + "/" + b : b + "/" + a);

export function productsOf(library: Library, workspace: string): ProductIndex {
	const byId = new Map<string, Offer[]>();
	const items = [...library.bookmark.values()]
		.filter(
			(b) =>
				b.workspace_id === workspace &&
				b.kind === "product" &&
				b.deleted_at === null &&
				b.set_aside === null,
		)
		.sort((a, b) => order(a.id, b.id))
		.map(offer);
	const groups = new Map<string, Offer[]>();
	for (const item of items) {
		const group = [item];
		byId.set(item.bookmark.id, group);
		groups.set(item.bookmark.id, group);
	}
	const decisions = library.productMatches.filter(
		(d) => byId.has(d.bookmark_id) && byId.has(d.other_id),
	);
	const pair = (d: ProductMatch) => key(d.bookmark_id, d.other_id);
	const rejected = new Set(decisions.filter((d) => !d.linked).map(pair));
	function join(a: string, b: string, manual: boolean) {
		const left = byId.get(a),
			right = byId.get(b);
		if (!left || !right) return false;
		if (left === right) return true;
		for (const x of left)
			for (const y of right) {
				if (rejected.has(key(x.bookmark.id, y.bookmark.id))) return false;
				if (
					!manual &&
					(x.bookmark.site === y.bookmark.site ||
						(x.barcode && y.barcode && x.barcode !== y.barcode))
				)
					return false;
			}
		groups.delete(right[0].bookmark.id);
		for (const item of right) {
			byId.set(item.bookmark.id, left);
			left.push(item);
		}
		return true;
	}
	for (const d of decisions.sort((a, b) => order(pair(a), pair(b))))
		if (d.linked) join(d.bookmark_id, d.other_id, true);
	const manual = new Map(byId);
	for (const field of ["barcode", "name"] as const) {
		const buckets = new Map<string, string[]>();
		for (const item of items) {
			const value = item[field];
			if (!value) continue;
			const candidates = buckets.get(value) ?? [];
			if (!candidates.some((a) => join(a, item.bookmark.id, false)))
				candidates.push(item.bookmark.id);
			buckets.set(value, candidates);
		}
	}
	return {
		groups,
		byId,
		reason(a, b) {
			if (manual.get(a.bookmark.id) === manual.get(b.bookmark.id))
				return "manual";
			return a.barcode && a.barcode === b.barcode ? "barcode" : "possible";
		},
	};
}

/** Search limits the visible offers without changing their identity. */
export function compareProducts(index: ProductIndex, shown: Bookmark[]) {
	const visible = new Set(shown.map((b) => b.id));
	const seen = new Set<Offer[]>();
	const result = [];
	for (const bookmark of shown) {
		const group = index.byId.get(bookmark.id);
		if (!group || seen.has(group)) continue;
		seen.add(group);
		const offers = group
			.filter((o) => visible.has(o.bookmark.id))
			.sort((a, b) => {
				const x = a.price,
					y = b.price;
				if (!x || !y) return Number(!x) - Number(!y);
				return order(x.currency, y.currency) || x.amount - y.amount;
			});
		const ranges = new Map<string, [number, number]>();
		for (const { price: p } of offers)
			if (p)
				ranges.set(p.currency, [
					ranges.get(p.currency)?.[0] ?? p.amount,
					p.amount,
				]);
		result.push({
			bookmark,
			group,
			offers: offers.map((item) => {
				const { price } = item;
				const range = price && ranges.get(price.currency);
				const reasons = new Set(
					group
						.filter((other) => other !== item)
						.map((other) => index.reason(item, other)),
				);
				const reason = (["manual", "barcode", "possible"] as const).find((r) =>
					reasons.has(r),
				);
				return {
					item,
					reason,
					lowest: Boolean(
						range &&
							price &&
							range[0] !== range[1] &&
							price.amount === range[0],
					),
				};
			}),
		});
	}
	return result;
}
