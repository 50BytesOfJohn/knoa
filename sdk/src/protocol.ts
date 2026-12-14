/**
 * The Knoa sync protocol, version 1: the contract between the API Worker and every client
 * (the Rust desktop app and the TypeScript web app, extension and phone apps).
 *
 * Every client keeps a local replica and reads only from it. It pushes its own changes as
 * mutations, pulls everyone's changes by version, and is poked over a WebSocket when there
 * is something to pull.
 *
 * Wire format: JSON, snake_case. Times are Unix seconds, UTC. Ids are lowercase UUIDs.
 */

export const PROTOCOL_VERSION = 1;

// ── Ids ────────────────────────────────────────────────────────────────────────────────

/** Random (v4). Minted by the client that creates the workspace. */
export type WorkspaceId = string;
/** Random (v4). Minted by the client that creates the folder. */
export type FolderId = string;
/**
 * UUID v5 of the URL, with the workspace id as the namespace, so two devices that import
 * the same bookmark make the same row.
 */
export type BookmarkId = string;

// ── Rows ───────────────────────────────────────────────────────────────────────────────

export type Origin = "ai" | "user";

/** `queued`: waiting for the cloud organizer. Devices keep their own queue states local. */
export const BOOKMARK_STATUSES = [
	"new",
	"queued",
	"organized",
	"failed",
] as const;
export type BookmarkStatus = (typeof BOOKMARK_STATUSES)[number];

export interface ListedTag {
	tag: string;
	description: string;
}

export interface Workspace {
	id: WorkspaceId;
	name: string;
	/** Index into the 12 inks. */
	color: number;
	position: number;
	instructions: string;
	/** Whether the guideline is on. */
	screening: boolean;
	guideline: string;
	only_listed_tags: boolean;
	/** At most 40 tags, each hint at most 60 characters. */
	tag_list: ListedTag[];
}

export interface Folder {
	id: FolderId;
	workspace_id: WorkspaceId;
	/**
	 * The parent folder, in the same workspace; null at the top level. Folders nest at most
	 * three levels (`MAX_FOLDER_DEPTH`). The server never stores a cycle, a missing parent or
	 * a deeper tree, and clients show a folder whose parent breaks these at the top level.
	 * A `put` leaves it out rather than sending null to create a top-level folder, so an
	 * API from before nesting, which refuses columns it doesn't know, still takes it.
	 */
	parent_id: FolderId | null;
	name: string;
	description: string;
	auto_assign: boolean;
	color: number;
	/** 45..=330 degrees; wins over `color`. */
	hue: number | null;
	/** A glyph name or one emoji (see `parseFolderIcon`); anything else is the folder shape. */
	icon: string | null;
	/** Order among the folder's siblings. */
	position: number;
}

export interface Bookmark {
	id: BookmarkId;
	workspace_id: WorkspaceId;
	url: string;
	title: string;
	/** Host without `www.`. */
	site: string;
	added_at: number;
	up_next: boolean;
	/** The user kept it or added it by hand: the guideline never sets it aside. */
	kept: boolean;
	/** When it went to Trash; null while in the library. */
	deleted_at: number | null;
	browser_folder: string | null;

	// Written by whoever organizes: the cloud organizer or, for `device` accounts, a device.
	status: BookmarkStatus;
	kind: string | null;
	summary: string | null;
	/**
	 * Who wrote `summary`. Once the user has, an `ai` mutation's `summary` is left out: an
	 * API from before this column leaves it out of pulled rows, which read it as `ai`.
	 */
	summary_origin: Origin;
	fields: Record<string, unknown>;
	extras: [name: string, value: string][];
	set_aside: string | null;
	model: string | null;
	organized_at: number | null;
	error: string | null;
	/** Path of the thumbnail under `GET /img/`; null without one. */
	image_key: string | null;
	image_width: number | null;
	image_height: number | null;
}

/** One row per (bookmark, tag): either the tag is on the bookmark, or the user removed it. */
export interface BookmarkTag {
	bookmark_id: BookmarkId;
	tag: string;
	origin: Origin;
	/** The user removed it; the AI must not add it back. */
	excluded: boolean;
}

/** One row per (bookmark, folder), like {@link BookmarkTag}. */
export interface BookmarkFolder {
	bookmark_id: BookmarkId;
	folder_id: FolderId;
	origin: Origin;
	probability: number | null;
	excluded: boolean;
}

/** The page's readable text, for full-text search. Only pulled by clients that ask. */
export interface BookmarkText {
	bookmark_id: BookmarkId;
	text: string;
}

/** One decision per pair, keyed by the two ascending bookmark UUIDs separated by /. */
export interface ProductMatch {
	bookmark_id: BookmarkId;
	other_id: BookmarkId;
	linked: boolean;
}

export interface Rows {
	product_match: ProductMatch;
	workspace: Workspace;
	folder: Folder;
	bookmark: Bookmark;
	bookmark_tag: BookmarkTag;
	bookmark_folder: BookmarkFolder;
	bookmark_text: BookmarkText;
}

export type Entity = keyof Rows;

export const ENTITIES = [
	"workspace",
	"folder",
	"bookmark",
	"bookmark_tag",
	"bookmark_folder",
	"bookmark_text",
	"product_match",
] as const satisfies readonly Entity[];

/**
 * A row's key within its entity: the id, or for the link rows `<bookmark_id>/<tag>` and
 * `<bookmark_id>/<folder_id>`. For `bookmark_text` it is the bookmark id.
 */
export type Key = string;

export const tagKey = (bookmark: BookmarkId, tag: string): Key =>
	`${bookmark}/${tag}`;
export const folderLinkKey = (bookmark: BookmarkId, folder: FolderId): Key =>
	`${bookmark}/${folder}`;

// ── Limits ─────────────────────────────────────────────────────────────────────────────

/**
 * The longest value the server takes per text column, in characters (Unicode code points).
 * A longer one gets the mutation `rejected` as `invalid`. Generous: clients keep values
 * well inside these.
 */
export const MAX_CHARS = {
	workspace: { name: 200, instructions: 10_000, guideline: 10_000 },
	folder: { name: 200, description: 2_000, icon: 100 },
	bookmark: {
		url: 8_192,
		title: 2_000,
		site: 300,
		browser_folder: 2_000,
		kind: 100,
		summary: 4_000,
		set_aside: 2_000,
		model: 200,
		error: 4_000,
	},
	bookmark_text: { text: 100_000 },
} as const;

/** A tag, after normalizing. A longer one in a `bookmark_tag` key is `invalid`. */
export const MAX_TAG_CHARS = 40;
/** A workspace's `tag_list` keeps its first 40 tags and cuts each hint to 60 characters. */
export const MAX_LISTED_TAGS = 40;
export const MAX_TAG_DESCRIPTION_CHARS = 60;
/** `bookmark.fields` and `bookmark.extras` each, as UTF-8 JSON. */
export const MAX_JSON_BYTES = 32 * 1024;

/** Creating a row past these counts is `invalid`. Folders count per workspace. */
export const MAX_WORKSPACES = 100;
export const MAX_FOLDERS_PER_WORKSPACE = 500;
/** Tag rows per bookmark, removed (`excluded`) ones included. */
export const MAX_TAGS_PER_BOOKMARK = 100;

// ── Push ───────────────────────────────────────────────────────────────────────────────

/**
 * One change a client made. The server applies mutations in the order they arrive, and the
 * last one to arrive wins, column by column.
 *
 * - `put` creates the row or changes the columns in `data`. Columns left out keep their
 *   value. Creating a row needs every column that has no default (see the server).
 *   A `put` on a deleted row brings it back as a new row.
 * - `delete` leaves a tombstone. Deleting a bookmark also deletes its tags, folder links
 *   and text; a folder, its links; a workspace, its folders and bookmarks. Clients do the
 *   same when they pull the tombstone. A bookmark's tags, folder links and text get
 *   tombstones of their own, because its id comes from its URL: adding the URL again
 *   replaces the bookmark's tombstone, and a client that missed it learns from these
 *   that the old children are gone. A folder's or workspace's children get none: clients
 *   never reuse their ids. A folder's subfolders aren't deleted with it: they move up to
 *   its parent with new versions, so an app that doesn't know about nesting can't strand
 *   them. Clients delete a whole subtree with one `delete` per folder, deepest first.
 *
 * A user's value beats the AI's: an `ai` mutation never changes or deletes a tag or folder
 * link whose origin is `user` or that is excluded, and never adds a link to a folder that
 * is gone. Such a mutation is answered `ignored`. An `ai` mutation's `summary` and
 * `summary_origin` are dropped once the bookmark's `summary_origin` is `user`, and its other
 * columns applied.
 */
export type Mutation = {
	[E in Entity]: {
		/** Made by the client (UUID), so sending it twice is harmless. */
		mid: string;
		entity: E;
		key: Key;
		actor: Origin;
	} & ({ op: "put"; data: Partial<Rows[E]> } | { op: "delete" });
}[Entity];

export interface PushRequest {
	/** At most {@link MAX_PUSH} mutations. */
	mutations: Mutation[];
}

export type MutationStatus = "applied" | "ignored" | "rejected";

/** `quota`: the account is at its bookmark limit. `invalid`: the mutation makes no sense. */
export type RejectReason = "quota" | "invalid";

export interface MutationResult {
	mid: string;
	status: MutationStatus;
	reason?: RejectReason;
}

export interface PushResponse {
	/** One per mutation, in order. Anything but a network or 5xx error is final: drop it. */
	results: MutationResult[];
	/** The library's version after this push. */
	version: number;
}

export const MAX_PUSH = 500;
/** The largest push request body, as UTF-8 JSON; a larger one is answered 413. */
export const MAX_PUSH_BYTES = 4 * 1024 * 1024;

// ── Pull ───────────────────────────────────────────────────────────────────────────────

/**
 * A row as of `version`. Every write gives its row the library's next version, so a client
 * that has applied everything up to its cursor only needs what comes after.
 */
export type Change = {
	[E in Entity]: { entity: E; key: Key; version: number } & (
		| { deleted: false; data: Rows[E] }
		| { deleted: true }
	);
}[Entity];

/** `GET /v1/sync/pull?cursor=0&limit=1000&texts=1`. `texts=1` includes `bookmark_text`. `products=1` includes `product_match`. */
export interface PullResponse {
	/** Ordered by version. Parents can come after their children: apply without assuming order. */
	changes: Change[];
	/** Pass as the next `cursor`. */
	cursor: number;
	/** There is more: pull again now. A page can hold fewer than `limit` changes when its rows are large. */
	more: boolean;
}

export const MAX_PULL = 1000;

// ── Poke ───────────────────────────────────────────────────────────────────────────────

/**
 * `GET /v1/sync/socket` upgrades to a WebSocket. Browsers can't set headers on it, so the
 * token travels as a subprotocol: `Sec-WebSocket-Protocol: knoa.v1, bearer.<token>`. The
 * server answers with `knoa.v1`.
 */
export const SOCKET_PROTOCOL = "knoa.v1";
export const SOCKET_TOKEN_PREFIX = "bearer.";

/** Server to client. `poke`: the library is at `version` now, pull if you are behind. */
export type ServerMessage =
	| { type: "poke"; version: number }
	| { type: "account" };

/** Client to server. The server answers the text `ping` with `pong`. */
export const PING = "ping";
export const PONG = "pong";

// ── Account ────────────────────────────────────────────────────────────────────────────

/** Bare ISO 639-1 codes. */
export const LANGUAGES = ["en", "pl", "de", "es", "fr"] as const;
export type Language = (typeof LANGUAGES)[number];
export const DEFAULT_LANGUAGE: Language = "en";

export type Plan = "free" | "pro";

/** What a plan allows. The server enforces these; clients show them. */
export interface PlanLimits {
	bookmarks: number;
	organized_per_month: number;
	/** Folders-only runs are cheap, but not free: a generous monthly number of them. */
	folders_only_per_month: number;
}

export const PLAN_LIMITS: Record<Plan, PlanLimits> = {
	/** A small cloud allowance to try Knoa's AI; anyone who saves links regularly needs Pro. */
	free: {
		bookmarks: 10_000,
		organized_per_month: 25,
		folders_only_per_month: 250,
	},
	pro: {
		bookmarks: 100_000,
		organized_per_month: 3_000,
		folders_only_per_month: 30_000,
	},
};

/** A Pro trial organizes enough to show what Pro does, not a free month of it. */
export const TRIAL_LIMITS: PlanLimits = {
	...PLAN_LIMITS.pro,
	organized_per_month: 600,
	folders_only_per_month: 6_000,
};

/** `GET /v1/me`. An `account` message on the socket says this changed. */
export interface Account {
	user_id: string;
	email: string | null;
	plan: Plan;
	/**
	 * Who organizes this account's bookmarks. `cloud` for subscribers, and for free accounts
	 * while this month's free allowance has room: devices leave their own organizer off.
	 * `device` for free accounts once it is used up: a Mac with the user's own key does it
	 * and pushes the result. An `account` message on the socket says this changed.
	 */
	organizer: "cloud" | "device";
	limits: Pick<PlanLimits, "bookmarks" | "organized_per_month">;
	usage: { bookmarks: number; organized_this_month: number };
	billing: Billing;
	/** The user's language for every client's UI and for the AI's writing. null until a client sets it. */
	language: Language | null;
}

/** `PUT /v1/me/language`. Answers the updated {@link Account}; the server also sends `account` on the socket. */
export interface LanguageRequest {
	language: Language;
}

/** The account's Pro subscription, for showing it and for offering one. */
export interface Billing {
	/** `none` without Pro. A trial is Pro, with smaller limits until it converts. */
	status: "none" | "trialing" | "active";
	/** Unix seconds when the trial or the paid period ends; null without Pro. */
	period_end: number | null;
	/** Pro ends at `period_end` instead of renewing. */
	cancel_at_period_end: boolean;
	/** A checkout now starts with a free trial: the account has never had Pro. */
	trial_available: boolean;
}

// ── MCP ────────────────────────────────────────────────────────────────────────────────

/** What AI clients connected over MCP may do. */
export type McpAccess = "off" | "read" | "full";

export interface McpSettings {
	/** Applies to every workspace without an entry in `workspaces`. */
	access: McpAccess;
	/** Exceptions by workspace id. A workspace not listed uses `access`. */
	workspaces: Record<string, McpAccess>;
}

/** `GET` and `PUT /v1/mcp/settings`. `url` is the address users paste into an AI client. */
export interface McpSettingsResponse extends McpSettings {
	url: string;
}

// ── Billing ────────────────────────────────────────────────────────────────────────────

export type BillingPeriod = "month" | "annual";

/**
 * `POST /v1/billing/checkout`: a Polar checkout for Pro, with a trial when
 * `trial_available`. Answers {@link BillingUrlResponse}, or 409 `already_subscribed`.
 */
export interface BillingCheckoutRequest {
	period: BillingPeriod;
}

/**
 * The page to send the user to. `POST /v1/billing/portal` answers it too, with Polar's
 * customer portal, or 404 `no_subscription` for an account that never had Pro.
 */
export interface BillingUrlResponse {
	url: string;
}

/** `POST /v1/billing/refresh`: the plan after checking Polar again, say after a checkout. */
export interface BillingRefreshResponse {
	plan: Plan;
}

/** The billing routes' own error codes. Any of them can also answer 502 `unavailable`. */
export const BILLING_ERROR = {
	alreadySubscribed: "already_subscribed",
	noSubscription: "no_subscription",
	unavailable: "billing_unavailable",
} as const;

/**
 * `POST /v1/organize`: run the cloud organizer again, within the month's allowance. New
 * bookmarks are queued without asking. A free account's request takes only what this
 * month's free room fits and answers `pending: 0`: nothing waits for the next month. Its
 * folders-only runs, too, only while full runs have room, so while it organizes in the cloud.
 */
export interface OrganizeRequest {
	scope:
		| { bookmarks: BookmarkId[] }
		| { workspace: WorkspaceId }
		| { all: true };
	/** Only ask the folder classifier again, over what the bookmark already has. */
	folders_only: boolean;
}

export interface OrganizeResponse {
	/** Queued by this call. */
	queued: number;
	/** Still to be queued this month, on the server's own schedule: no need to ask again. */
	pending: number;
	/**
	 * Only for a `{ bookmarks }` scope: the requested ids the server has taken on, because
	 * this call queued them, they already had a job, they are remembered to run later (Pro),
	 * or they are no longer in the library so there is nothing to do. A client can forget
	 * exactly these and keep asking about the rest, which were refused: a free account with
	 * no room left this month. Missing from older servers and for other scopes.
	 */
	accepted?: BookmarkId[];
}

/** `GET /v1/workspaces`: the account's workspaces, for clients that keep no replica. */
export interface WorkspacesResponse {
	workspaces: { id: WorkspaceId; name: string }[];
}

/**
 * `POST /v1/bookmarks`: save one link, for clients that keep no replica (the browser
 * extension). A new URL becomes a kept bookmark queued for organizing; one in Trash comes
 * back; one already in the library stays as it is. 403 `quota` at the plan's limit.
 */
export interface SaveRequest {
	workspace_id: WorkspaceId;
	url: string;
	/** The tab's title, used as the bookmark's title instead of the URL. */
	title?: string;
	/**
	 * The page as the user saw it, cut down by the extension: read instead of fetching the
	 * page, then deleted. At most `MAX_SNAPSHOT_BYTES` of UTF-8, or 413.
	 */
	snapshot?: string;
}

export type SaveOutcome = "added" | "restored" | "existing";

export interface SaveResponse {
	bookmark_id: BookmarkId;
	outcome: SaveOutcome;
}

export const MAX_SNAPSHOT_BYTES = 1024 * 1024;

/**
 * `PUT /v1/images/<bookmark_id>` with the image as the body (png, jpeg, gif or webp, at
 * most 8 MiB) and `x-image-width` / `x-image-height` headers stores a thumbnail a device
 * fetched and sets the bookmark's image columns.
 */
export interface ImageResponse {
	image_key: string;
}

/**
 * `GET /v1/search?q=<text>&workspace=<id>&limit=50` (at most 200): full-text search on the
 * server, which also covers page text. Every word matches as a prefix; best match first.
 * Trashed and set-aside bookmarks are included: filter them on the client.
 */
export interface SearchResponse {
	bookmarks: BookmarkId[];
}

/** Every error response: `{ "error": "<code>", "message": "..." }`. */
export interface ErrorResponse {
	error: string;
	message: string;
}
