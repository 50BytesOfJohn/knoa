//! Fetching bookmarks' thumbnails again outside the organizing queue, so it neither waits
//! behind a long import nor touches what the AI wrote: when the user asks, and when a
//! thumbnail left the cache with no copy on the server.

use std::{collections::HashMap, sync::Arc, time::Duration};

use futures::{StreamExt as _, future, stream};
use gpui::{App, AppContext as _, AsyncApp, Context, Entity, Global, Task};
use knoa_core::{Bookmark, BookmarkId, Image};
use knoa_fetch::Fetcher;
use knoa_store::BookmarkIdentity;

use crate::{
    services::network::Network,
    state::{database::Database, library::Library, rewritten_images::RewrittenImages},
};

/// How long a refresh that found nothing says so.
const SHOW_OUTCOME_FOR: Duration = Duration::from_secs(4);

/// Pages fetched at once when getting back the thumbnails the cache lost.
const REFETCH_AT_ONCE: usize = 4;

/// Where a bookmark's refresh stands. Only the last refresh is remembered, and only briefly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    Running,
    /// The page has no image that works as a preview.
    NoImage,
    /// The page couldn't be fetched.
    Failed,
}

pub struct Thumbnails {
    library: Entity<Library>,
    fetcher: Arc<Fetcher>,
    /// Each refresh with the task that runs it, or that later forgets its outcome.
    refreshes: HashMap<BookmarkId, (Refresh, Task<()>)>,
    /// Getting back the thumbnails the cache lost. A later batch waits for this one.
    refetching: Option<Task<()>>,
}

struct ThumbnailsGlobal(Entity<Thumbnails>);

impl Global for ThumbnailsGlobal {}

impl Thumbnails {
    pub fn init(library: Entity<Library>, fetcher: Arc<Fetcher>, cx: &mut App) {
        let thumbnails = cx.new(|_| Thumbnails {
            library,
            fetcher,
            refreshes: HashMap::new(),
            refetching: None,
        });
        cx.set_global(ThumbnailsGlobal(thumbnails));
    }

    pub fn entity(cx: &App) -> Entity<Thumbnails> {
        cx.global::<ThumbnailsGlobal>().0.clone()
    }

    pub fn refresh_of(&self, id: BookmarkId) -> Option<Refresh> {
        self.refreshes.get(&id).map(|(refresh, _)| *refresh)
    }

    /// Fetches the bookmark's page again and keeps its image if it has one. A page without
    /// one leaves the old thumbnail in place.
    pub fn refresh(&mut self, bookmark: Bookmark, cx: &mut Context<'_, Thumbnails>) {
        let id = bookmark.id;
        if self.refresh_of(id) == Some(Refresh::Running) {
            return;
        }
        let fetch = self.fetch(cx);
        let task = cx.spawn(async move |this, cx| {
            let outcome = fetch.image(bookmark, cx).await;
            let _ = this.update(cx, |this, cx| this.finish(id, outcome, cx));
        });
        self.refreshes.insert(id, (Refresh::Running, task));
        cx.notify();
    }

    /// Fetches the pages of bookmarks whose thumbnails left the cache with no copy on the
    /// server, a few at a time. A page that fails or has no image leaves its bookmark
    /// without one, as a refresh by hand would.
    pub fn refetch(&mut self, ids: Vec<BookmarkId>, cx: &mut Context<'_, Thumbnails>) {
        if ids.is_empty() {
            return;
        }
        tracing::info!(count = ids.len(), "fetching lost thumbnails again");
        let previous = self.refetching.take();
        let fetch = self.fetch(cx);
        self.refetching = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let app = cx.clone();
            let fetches = ids.into_iter().map(move |id| {
                let (fetch, cx) = (fetch.clone(), app.clone());
                async move {
                    let bookmark = fetch.live_bookmark(id, &cx).await?;
                    fetch.image(bookmark, &cx).await.ok()
                }
            });
            let mut found = stream::iter(fetches)
                .buffer_unordered(REFETCH_AT_ONCE)
                .filter_map(future::ready)
                .ready_chunks(REFETCH_AT_ONCE);
            while let Some(images) = found.next().await {
                if this.update(cx, |this, cx| this.keep(images, cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn fetch(&self, cx: &App) -> Fetch {
        Fetch {
            database: self.library.read(cx).database(),
            fetcher: self.fetcher.clone(),
            network: Network::handle(cx),
        }
    }

    fn finish(
        &mut self,
        id: BookmarkId,
        outcome: Result<(BookmarkIdentity, Image), Refresh>,
        cx: &mut Context<'_, Thumbnails>,
    ) {
        match outcome {
            Ok(found) => {
                self.refreshes.remove(&id);
                self.keep(vec![found], cx);
            }
            Err(refresh) => {
                let forget = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SHOW_OUTCOME_FOR).await;
                    let _ = this.update(cx, |this, cx| {
                        this.refreshes.remove(&id);
                        cx.notify();
                    });
                });
                self.refreshes.insert(id, (refresh, forget));
            }
        }
        cx.notify();
    }

    /// Saves fetched images on the bookmarks that are still what they were when fetched.
    fn keep(&mut self, images: Vec<(BookmarkIdentity, Image)>, cx: &mut Context<'_, Thumbnails>) {
        let rewritten = RewrittenImages::handle(cx);
        for (_, image) in &images {
            rewritten.add(image.path.clone());
        }
        self.library.update(cx, |library, cx| {
            library.change(cx, move |store| {
                for (identity, image) in &images {
                    store.set_image_if_current(identity, image)?;
                }
                Ok(())
            });
        });
    }
}

/// What fetching a thumbnail needs, owned so it can leave the entity.
#[derive(Clone)]
struct Fetch {
    database: Arc<Database>,
    fetcher: Arc<Fetcher>,
    network: tokio::runtime::Handle,
}

impl Fetch {
    /// The bookmark's page image, for its row as it is now, so that an edit made while the
    /// page loads wins.
    async fn image(
        self,
        bookmark: Bookmark,
        cx: &AsyncApp,
    ) -> Result<(BookmarkIdentity, Image), Refresh> {
        let (id, url) = (bookmark.id, bookmark.url.clone());
        let database = self.database;
        let identity = cx
            .background_spawn(async move { database.read().bookmark_identity(&bookmark) })
            .await;
        let identity = match identity {
            Ok(Some(identity)) => identity,
            Ok(None) => return Err(Refresh::Failed),
            Err(err) => {
                tracing::error!(?id, "can't read thumbnail identity: {err}");
                return Err(Refresh::Failed);
            }
        };
        let fetcher = self.fetcher;
        match self
            .network
            .spawn(async move { fetcher.fetch(&url).await })
            .await
        {
            Ok(Ok(fetched)) => fetched
                .page
                .image
                .map(|image| (identity, image))
                .ok_or(Refresh::NoImage),
            Ok(Err(err)) => {
                tracing::info!(?id, "can't fetch the thumbnail: {err}");
                Err(Refresh::Failed)
            }
            Err(err) => {
                tracing::error!(?id, "thumbnail task failed: {err}");
                Err(Refresh::Failed)
            }
        }
    }

    /// The bookmark as it is now, unless it went to Trash or away.
    async fn live_bookmark(&self, id: BookmarkId, cx: &AsyncApp) -> Option<Bookmark> {
        let database = self.database.clone();
        let bookmark = cx
            .background_spawn(async move { database.read().bookmark(id) })
            .await;
        match bookmark {
            Ok(bookmark) => bookmark.filter(|b| b.deleted_at.is_none()),
            Err(err) => {
                tracing::error!(?id, "can't read the bookmark: {err}");
                None
            }
        }
    }
}
