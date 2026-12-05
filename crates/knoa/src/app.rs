//! Application bootstrap: state, services, actions, menus and the main window.

use std::sync::Arc;

use anyhow::Context as _;
use gpui::{
    App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use knoa_paths::{Channel, Paths};

use crate::{
    i18n,
    paths::AppPaths,
    services::{
        ai, bridge, cloud::Cloud, credentials::Credentials, housekeeping, network::Network,
        organizer::Organizer, sync, thumbnails::Thumbnails, updates::Updates,
    },
    state::{
        database::Database,
        library::Library,
        rewritten_images::RewrittenImages,
        settings::{self, SettingsFile},
    },
    ui::{RootView, backdrop, theme::Theme},
};

pub fn app_name() -> &'static str {
    Channel::current().name()
}

pub fn init(cx: &mut App) -> anyhow::Result<()> {
    gpui_component::init(cx);
    let paths = Paths::new()?;
    let first_launch = !paths.settings().exists();
    cx.set_global(SettingsFile::load(paths.settings()));
    if first_launch {
        // Existing users keep English; someone new starts in their Mac's language.
        SettingsFile::update(cx, |s| s.language = i18n::system_language());
    }
    i18n::init(SettingsFile::get(cx).language);
    skip_onboarding_in_dev(cx);
    Theme::apply(&SettingsFile::get(cx).theme.clone(), cx);
    crate::ui::motion::follow_system_setting(cx);
    Credentials::init(paths.dev_credentials(), cx);
    Network::init(cx)?;

    let database = Database::open(&paths.database())
        .with_context(|| format!("opening {}", paths.database().display()))?;
    settings::adopt_legacy(&mut database.write(), cx)
        .context("moving settings into the workspace")?;
    let library = cx.new(|cx| Library::new(Arc::new(database), cx));
    backdrop::remove_unused_copies(paths.support.clone(), cx);
    sync::init(&library, cx);
    let fetcher = Arc::new(knoa_fetch::Fetcher::new(paths.thumbnails())?);
    RewrittenImages::init(cx);
    Organizer::init(library.clone(), fetcher.clone(), cx);
    // Before the organizer's first round, so it knows whether the cloud has the queue.
    Cloud::init(library.clone(), fetcher.clone(), cx);
    Thumbnails::init(library.clone(), fetcher, cx);
    housekeeping::start(&library, paths.thumbnails(), cx);
    ai::connect(cx);
    bridge::register(cx);
    bridge::listen(&paths.bridge_socket(), library.clone(), cx);
    cx.set_global(AppPaths(paths));

    Updates::init(cx);
    crate::menus::init(cx);
    crate::ui::bind_keys(cx);

    // A single-window app: closing it should end the process.
    cx.on_window_closed(|cx, _window_id| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    open_main_window(library, cx)?;
    cx.activate(true);
    Ok(())
}

/// Lets scripted and manual testing start on the main screen of a fresh library, as if
/// onboarding was finished with no browsers chosen and the default workspace.
fn skip_onboarding_in_dev(cx: &mut App) {
    if Channel::current() == Channel::Dev
        && std::env::var_os("KNOA_SKIP_ONBOARDING").is_some_and(|v| v == "1")
        && !SettingsFile::get(cx).onboarded
    {
        tracing::info!("skipping onboarding: KNOA_SKIP_ONBOARDING=1");
        SettingsFile::update(cx, |s| s.onboarded = true);
    }
}

fn open_main_window(library: gpui::Entity<Library>, cx: &mut App) -> anyhow::Result<()> {
    let bounds = match SettingsFile::get(cx).window {
        Some(frame) => Bounds::new(
            point(px(frame.x), px(frame.y)),
            size(px(frame.width), px(frame.height)),
        ),
        None => Bounds::centered(None, size(px(1280.), px(820.)), cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(900.), px(560.))),
        titlebar: Some(TitlebarOptions {
            title: Some(app_name().into()),
            appears_transparent: true,
            traffic_light_position: Some(crate::ui::traffic_light_position()),
        }),
        app_id: Some(Channel::current().app_id().into()),
        ..Default::default()
    };

    cx.open_window(options, |window, cx| {
        let root = cx.new(|cx| RootView::new(library, window, cx));
        cx.new(|cx| gpui_component::Root::new(root, window, cx))
    })
    .context("opening the main window")?;
    Ok(())
}
