import { expect, it } from "vitest";
import { FakeServer } from "../src/fake-server";
import {
	createWorkspace,
	matchProducts,
	deleteForGood,
} from "../src/mutations";
import { productsOf, compareProducts } from "../src/products";
import type { Mutation } from "../src/protocol";
import { clientFor, started } from "./fixtures";

it("keeps product decisions across devices and removes them with either bookmark", async () => {
	const server = new FakeServer();
	const first = await started(clientFor(server));
	const { id, mutation } = createWorkspace("Personal", 0);
	const ids = ["a", "b", "c", "d"];
	const offers = ids.map(
		(key, i): Mutation => ({
			entity: "bookmark",
			actor: "user",
			op: "put",
			key,
			mid: key,
			data: {
				id: key,
				workspace_id: id,
				site: key + ".example",
				url: "https://" + key + ".example",
				kind: "product",
				title: i === 1 ? "Headphones" : i === 3 ? "Other" : "Sony XM5 Black",
				fields: {
					brand: "Sony",
					gtin: ["4006381333931", "04006381333931", null, "036000291452"][i],
					price: [20, 15, 2, 1][i],
					currency: i === 2 ? "USD" : "EUR",
				},
			},
		}),
	);
	first.mutate([mutation, ...offers]);
	await first.settled();
	const second = await started(clientFor(server));
	const current = () => productsOf(second.getSnapshot().library, id);
	expect(current().groups.size).toBe(2);
	const ranked = compareProducts(current(), [
		...second.getSnapshot().library.bookmark.values(),
	]);
	expect(ranked[0].offers.map((o) => [o.item.bookmark.id, o.lowest])).toEqual([
		["b", true],
		["a", false],
		["c", false],
	]);
	second.mutate([matchProducts("d", "c", true)]);
	await second.settled();
	expect(
		current()
			.byId.get("d")
			?.map((o) => o.bookmark.id),
	).toEqual(["c", "d"]);
	first.sync();
	await first.settled();
	expect(first.getSnapshot().library.productMatches).toEqual([
		{ bookmark_id: "c", other_id: "d", linked: true },
	]);
	first.mutate(["a", "b", "c"].map((k) => matchProducts(k, "d", false)));
	await first.settled();
	second.sync();
	await second.settled();
	expect(current().groups.size).toBe(2);
	second.mutate([deleteForGood("d")]);
	await second.settled();
	expect(second.getSnapshot().library.productMatches).toEqual([]);
	first.stop();
	second.stop();
});

it("matches manufacturer models across languages and keeps variants separate", async () => {
	const client = await started(clientFor(new FakeServer()));
	const { id, mutation } = createWorkspace("Personal", 0);
	const rows = [
		["Słuchawki Sony WH-1000XM5 Czarny", "WH-1000XM5 black"],
		["Sony WH-1000XM5 Zwart", "WH 1000XM5 Black"],
		["Sony WH-1000XM5", "WH-1000XM5 silver"],
		["Sony WH-1000XM5", "WH-1000XM5SA black"],
	].map(([title, model], i): Mutation => ({
		entity: "bookmark", actor: "user", op: "put", key: String(i), mid: String(i),
		data: {
			id: String(i), workspace_id: id, site: i + ".example",
			url: "https://" + i + ".example", kind: "product", title,
			fields: { brand: "Sony", model },
		},
	}));
	client.mutate([mutation, ...rows]);
	await client.settled();
	const index = productsOf(client.getSnapshot().library, id);
	expect(index.groups.size).toBe(3);
	expect(index.byId.get("0")).toHaveLength(2);
	client.stop();
});
