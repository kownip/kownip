//! Acquisition: finding and downloading new media (requests, indexers,
//! download clients, the wanted engine). It is off unless
//! `KOWNIP_ACQUISITION_ENABLED` turns it on, and then none of it is built.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use moss_accounts::access;
use moss_acquisition::clients::store::Store as ClientStore;
use moss_acquisition::holds::{self, Holds};
use moss_acquisition::live_rules::LiveRules;
use moss_acquisition::poll::{self, PollWaker};
use moss_acquisition::requests::Requests;
use moss_acquisition::usenet_health::{self, UsenetHealth};
use moss_acquisition::{
    blocklist, client_redownload, grab, import, naming, quality, redownload, streams, titles,
    wanted,
};
use moss_admin::settings::service::Stored;
use moss_config::Config;
use moss_download::{engine_torrent, engine_usenet};
use moss_jobs::schedules;
use moss_jobs::tasks::Scheduler;
use moss_platform::background::Background;
use moss_platform::changes;
use moss_platform::db::Db;
use moss_platform::identity;
use tokio::sync::Notify;

use super::{EngineInvalidator, Log, Result};

/// The setting that turns acquisition on.
pub const ENABLED: &str = "KOWNIP_ACQUISITION_ENABLED";

/// The settings of other pages that have an effect only with acquisition on.
/// The portal hides the same ones (`ACQUISITION_ONLY` in `settingsModel.ts`).
const ONLY_SETTINGS: [&str; 7] = [
    "KOWNIP_SEARCH_ONLINE_FOR_USERS",
    "KOWNIP_SEARCH_ONLINE_PER_MINUTE",
    "KOWNIP_SEARCH_METADATA_MAX_SIZE",
    "KOWNIP_METADATA_EPISODES_WITHOUT_FILES",
    moss_files::jobs::strm::FILES_KEY,
    "KOWNIP_EXPORT_SABNZBD_ENABLED",
    "KOWNIP_EXPORT_SABNZBD_CATEGORIES",
];

/// The job kinds that only acquisition starts.
pub const JOB_KINDS: [&str; 8] = [
    titles::JOB_KIND,
    moss_acquisition::requests::JOB_KIND,
    wanted::JOB_MISSING,
    wanted::JOB_CUTOFF,
    wanted::JOB_RSS,
    holds::HELD.job,
    usenet_health::JOB,
    client_redownload::JOB,
];

/// Whether a setting has an effect only with acquisition on. The switch
/// itself does not count.
pub fn is_only_setting(key: &str, page: &str) -> bool {
    key != ENABLED && (page == "acquisition" || ONLY_SETTINGS.contains(&key))
}

/// The running acquisition services.
pub struct Acquisition {
    /// Title requests: search, grab and follow.
    pub requests: Arc<Requests>,
    /// The Usenet stream health checks (the job and the check-now route).
    pub usenet_health: Arc<UsenetHealth>,
    /// Wakes the download poller.
    pub poll_waker: PollWaker,
    /// The downloads of other apps on the built-in Usenet downloaders.
    pub usenet_jobs: Arc<moss_usenet_api::jobs::Jobs>,
    /// What the settings of the Downloads page change without a restart.
    pub releases: Arc<ReleaseSettings>,
}

/// The limits every release must pass, and when the RSS sync runs.
pub struct ReleaseSettings {
    pub rules: LiveRules,
    rss: wanted::RssTimer,
}

impl ReleaseSettings {
    /// Applies the new value of one of the settings.
    pub fn set(&self, key: &str, value: i64) {
        if key == wanted::RSS_SETTING {
            self.rss.set_minutes(value);
            return;
        }
        let mut limits = self.rules.limits();
        let value = limit(value);
        match key {
            MINIMUM_AGE => limits.minimum_age_minutes = value,
            RETENTION => limits.retention_days = value,
            MAXIMUM_SIZE => limits.maximum_size_mb = value,
            _ => return,
        }
        self.rules.set_limits(limits);
    }
}

/// The settings with the limits every release must pass.
pub const MINIMUM_AGE: &str = "KOWNIP_ACQUISITION_MINIMUM_AGE_MINUTES";
pub const RETENTION: &str = "KOWNIP_ACQUISITION_RETENTION_DAYS";
pub const MAXIMUM_SIZE: &str = "KOWNIP_ACQUISITION_MAXIMUM_SIZE_MB";

/// A limit as the release rules take it. The registry keeps it in range.
fn limit(value: i64) -> u32 {
    u32::try_from(value.max(0)).unwrap_or(u32::MAX)
}

/// What [`start`] builds on.
pub(super) struct Parts<'a> {
    pub cfg: &'a Config,
    pub db: &'a Db,
    pub store: &'a Arc<moss_catalog::Store>,
    pub access: &'a Arc<access::Service>,
    pub engine: &'a Arc<dyn moss_vodengine::Engine>,
    pub metadata: &'a Arc<moss_metadata::Service>,
    pub metadata_tasks: &'a Arc<moss_metadata::Tasks>,
    pub scheduler: &'a Arc<Scheduler>,
    pub schedules: &'a Arc<schedules::Registry>,
    pub scans: &'a Arc<moss_scan::Starter>,
    pub background: &'a Background,
    /// The built-in Usenet downloaders, one per client (each with its own NNTP pool and jobs; the segment cache is shared).
    pub usenet: &'a Arc<engine_usenet::UsenetRuntimes>,
}

/// Turns acquisition on for an install that already uses it (it has an indexer
/// or a download client) and where nobody chose: an older kownip had no switch.
/// The choice is stored, so an admin can turn it off afterwards.
pub(super) async fn keep_after_upgrade(
    cfg: &mut Config,
    db: &Db,
    settings: &dyn Stored,
    log: &dyn Log,
) -> Result<()> {
    if cfg.acquisition_enabled.is_some() || !ClientStore::new(db.clone()).in_use().await? {
        return Ok(());
    }
    cfg.acquisition_enabled = Some(true);
    log.info(
        "acquisition is on: this install has indexers or download clients",
        &[("setting", ENABLED.to_string())],
    );
    let choice = BTreeMap::from([(ENABLED.to_string(), "true".to_string())]);
    if let Err(e) = settings.apply(choice, Vec::new()).await {
        log.warn(
            "cannot store that acquisition is on; the next start checks again",
            &[("error", e.to_string())],
        );
    }
    Ok(())
}

/// Builds the services, registers their job kinds and starts their timers.
/// Call it before the scheduler runs.
pub(super) async fn start(parts: Parts<'_>) -> Result<Acquisition> {
    let Parts {
        cfg,
        db,
        store,
        access,
        engine,
        metadata,
        metadata_tasks,
        scheduler,
        schedules,
        scans,
        background,
        usenet,
    } = parts;
    let access = || Arc::clone(access) as Arc<dyn identity::Access>;
    let invalidator = || {
        Arc::new(EngineInvalidator {
            engine: Arc::clone(engine),
        }) as Arc<dyn moss_catalog::libraries::Invalidator>
    };
    let clients = ClientStore::new(db.clone());
    // Indexers saved by an older moss: decide once whether each base URL is on
    // the local network (the indexer outbound rule).
    clients
        .settle_base_local(&moss_download::indexer::Outbound::new())
        .await
        .map_err(|e| format!("app: {e}"))?;

    // New grabs and finished built-in Usenet jobs wake the download poller,
    // so their state and import follow at once.
    let poll_waker = PollWaker::default();
    let rules = LiveRules::new(moss_release::ReleaseLimits {
        minimum_age_minutes: limit(cfg.acquisition_minimum_age_minutes),
        retention_days: limit(cfg.acquisition_retention_days),
        maximum_size_mb: limit(cfg.acquisition_maximum_size_mb),
    });
    let title_search = Arc::new(
        titles::TitleSearch::from_db(db.clone(), poll_waker.clone())
            .with_rules(rules.clone())
            .with_usenet(Arc::clone(usenet)),
    );
    titles::register(scheduler, &title_search)?;
    wanted::register(
        scheduler,
        &Arc::new(wanted::Wanted::new(Arc::clone(&title_search))),
    )?;

    // Usenet stream health checks; a scan wakes the seeding.
    let usenet_health = Arc::new(
        UsenetHealth::new(
            db.clone(),
            Arc::clone(store),
            Some(invalidator()),
            background,
            Arc::clone(usenet),
        )
        .with_research(Arc::clone(&title_search) as _),
    );
    usenet_health::register(scheduler, &usenet_health)?;
    let health_wake = Arc::new(Notify::new());
    {
        let wake = Arc::clone(&health_wake);
        changes::listen(
            db.changes(),
            &[changes::Kind::Scanned],
            background,
            "usenet.health.scanned",
            Arc::new(move || wake.notify_one()),
        );
    }

    // Removing the files of a download client's gone source
    // (`dependents=redownload`).
    client_redownload::register(
        scheduler,
        Arc::new(client_redownload::Redownload::new(
            Arc::clone(store),
            Some(invalidator()),
            Some(Arc::clone(&title_search) as _),
        )),
    )?;

    let requests = Arc::new(
        Requests::from_db(
            db.clone(),
            Arc::clone(store),
            background.clone(),
            poll_waker.clone(),
        )
        .with_rules(rules.clone())
        .with_title_details(Arc::clone(metadata) as _)
        .with_title_art(Arc::clone(metadata_tasks) as _)
        .with_access(access())
        .with_usenet(Arc::clone(usenet))
        .with_jobs(Arc::clone(scheduler)),
    );
    requests.register_jobs()?;
    requests.set_approval(!cfg.acquisition_approval_off);
    // The releases the delay profile or the minimum age holds back.
    let holds = Holds::new(Arc::clone(&title_search), Arc::clone(&requests));
    holds.register(scheduler)?;

    // The built-in engines start on first use; on-demand files read through
    // them.
    let data_dir = Path::new(&cfg.data_dir);
    engine_torrent::configure(engine_torrent::EngineOptions {
        folder: data_dir.join("torrents"),
        listen_port: Some(0),
        dht: true,
        trackers: true,
        persistence: true,
        initial_peers: Vec::new(),
    });
    // The built-in torrent client's pause and speed limit, now that the engine
    // can start.
    if let Err(error) = moss_acquisition::downloaders::sync(db, usenet).await {
        tracing::warn!(%error, "downloaders: the built-in clients did not all start");
    }

    // The download poller: follows grabs, imports finished downloads,
    // blocklists failed ones.
    let importer = import::Importer::new(
        Arc::clone(store) as _,
        naming::Store::new(db.clone()),
        quality::Store::new(db.clone()),
        Some(Arc::clone(scans) as _),
    )
    .with_streams(Arc::new(streams::EngineStreams::new(
        Arc::clone(usenet),
        db.clone(),
    )))
    .with_marks(db.clone());
    let poller = Arc::new(
        poll::Poller::new(
            grab::GrabStore::new(db.clone()),
            clients,
            blocklist::Blocklist::new(db.clone()),
            importer,
            poll_waker.clone(),
        )
        .with_usenet(Arc::clone(usenet))
        .with_events(redownload::events(
            Arc::clone(&requests),
            Arc::clone(&title_search),
            background.clone(),
        )),
    );
    let waker = poller.waker();
    usenet.on_settled(move || waker.wake());
    poller.register(scheduler)?;
    requests.register_sweep(scheduler)?;

    poller.start(Arc::clone(scheduler), Arc::clone(schedules), background);
    Arc::clone(&requests).start_sweep(Arc::clone(scheduler), Arc::clone(schedules));
    // The wanted engine's timers (missing, cutoff, RSS sync).
    let rss = wanted::start_timers(
        Arc::clone(scheduler),
        Arc::clone(schedules),
        cfg.acquisition_rss_interval_minutes,
        background,
    );
    holds.start(Arc::clone(scheduler), Arc::clone(schedules), background);
    usenet_health::start_timer(
        Arc::clone(scheduler),
        Arc::clone(schedules),
        Arc::clone(&usenet_health),
        health_wake,
        background,
    );
    Ok(Acquisition {
        requests,
        usenet_health,
        poll_waker,
        usenet_jobs: Arc::new(moss_usenet_api::jobs::Jobs::new(
            ClientStore::new(db.clone()),
            Arc::clone(usenet),
            &cfg.export_sabnzbd_categories,
        )),
        releases: Arc::new(ReleaseSettings { rules, rss }),
    })
}
