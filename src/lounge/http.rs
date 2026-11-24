//! The Lounge Rooms HTTP API (plan 3.5, 3.9 and 3.10): create, list, current,
//! lookup by code and the admin list. The socket lives in [`super::socket`].

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::actor::RoomHandle;
use super::registry::{CreateError, Registry};
use super::room::{Access, ListJoin, MemberView};
use super::wire;
use crate::accounts::{access, users};
use crate::catalog;
use crate::platform::api::{self, Failure};
use crate::platform::identity::{self, User};
use crate::playback::start::Items;
use crate::server::{add, Level};

/// Wrong codes a user may try per [`CODE_WINDOW`] (plan 3.5).
pub const CODE_ATTEMPTS: usize = 5;
/// The window of the wrong-code limit.
pub const CODE_WINDOW: Duration = Duration::from_secs(60);

/// What the lounge routes read from the rest of moss.
pub struct Handler {
    pub(crate) registry: Registry,
    store: Arc<catalog::Store>,
    pub(super) users: Arc<users::Service>,
    access: Arc<access::Service>,
    misses: Mutex<HashMap<String, Vec<Instant>>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    /// Absent: the room starts without a title.
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    file_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Serialize)]
struct Created {
    id: String,
    code: String,
    name: String,
}

#[derive(Serialize)]
struct UserRef {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct ItemRef {
    id: String,
    title: String,
    kind: &'static str,
}

#[derive(Serialize)]
struct ListEntryOut {
    id: String,
    name: String,
    host: UserRef,
    member_count: usize,
    /// Up to `LIST_MEMBERS` other users in the room, in join order; the host is not in it.
    members: Vec<UserRef>,
    join: &'static str,
    full: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    item: Option<ItemRef>,
}

#[derive(Serialize)]
struct Preview {
    id: String,
    name: String,
    host: UserRef,
    member_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    item: Option<ItemRef>,
}

#[derive(Serialize)]
struct Current {
    id: String,
    code: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    item: Option<ItemRef>,
}

#[derive(Serialize)]
struct AdminMember {
    user_id: String,
    name: String,
    connected: bool,
}

#[derive(Serialize)]
struct AdminEntry {
    id: String,
    name: String,
    code: String,
    host: UserRef,
    item_id: Option<String>,
    access: &'static str,
    phase: &'static str,
    members: Vec<AdminMember>,
}

fn items<T: Serialize>(items: Vec<T>) -> Response {
    #[derive(Serialize)]
    struct Body<T> {
        items: Vec<T>,
    }
    api::write_json(StatusCode::OK, &Body { items })
}

fn user_of(request: &Request) -> Result<User, Failure> {
    identity::user_from(request.extensions())
        .cloned()
        .ok_or_else(|| {
            Failure::Api(api::error(
                api::ErrorCode::Unauthenticated,
                "sign in required",
            ))
        })
}

fn room_not_found() -> Failure {
    Failure::Api(api::not_found("lounge_room", "", "no such lounge room"))
}

/// How many members besides the host a list entry names (the room card shows a few faces).
const LIST_MEMBERS: usize = 3;

/// The first `LIST_MEMBERS` distinct users of a member list other than `host`, in member order.
fn others(members: &[MemberView], host: &str) -> Vec<UserRef> {
    let mut seen = std::collections::BTreeSet::new();
    members
        .iter()
        .filter(|m| m.user_id != host && seen.insert(m.user_id.as_str()))
        .take(LIST_MEMBERS)
        .map(|m| UserRef {
            id: m.user_id.clone(),
            name: m.name.clone(),
        })
        .collect()
}

/// The distinct users of a member list.
fn member_count(members: &[MemberView]) -> usize {
    members
        .iter()
        .map(|m| m.user_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

impl Handler {
    /// The routes over `registry`.
    pub fn new(
        registry: Registry,
        store: Arc<catalog::Store>,
        users: Arc<users::Service>,
        access: Arc<access::Service>,
    ) -> Handler {
        Handler {
            registry,
            store,
            users,
            access,
            misses: Mutex::new(HashMap::new()),
        }
    }

    /// Registers the HTTP routes.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        let h = Arc::clone(self);
        add(mux, "POST /api/v1/lounges", Level::User, move |r| {
            let h = Arc::clone(&h);
            async move { api::finish(h.create(r).await) }
        });
        let h = Arc::clone(self);
        add(mux, "GET /api/v1/lounges", Level::User, move |r| {
            let h = Arc::clone(&h);
            async move { api::finish(h.list(r).await) }
        });
        let h = Arc::clone(self);
        add(mux, "GET /api/v1/lounges/current", Level::User, move |r| {
            let h = Arc::clone(&h);
            async move { api::finish(h.current(r).await) }
        });
        let h = Arc::clone(self);
        add(
            mux,
            "GET /api/v1/lounges/by-code/{code}",
            Level::User,
            move |r| {
                let h = Arc::clone(&h);
                async move { api::finish(h.by_code(r).await) }
            },
        );
        let h = Arc::clone(self);
        add(
            mux,
            "GET /api/v1/lounges/{id}/invitable",
            Level::User,
            move |r| {
                let h = Arc::clone(&h);
                async move { api::finish(h.invitable(r).await) }
            },
        );
        self.socket_route(mux);
        let h = Arc::clone(self);
        add(mux, "GET /api/v1/admin/lounges", Level::Admin, move |r| {
            let h = Arc::clone(&h);
            async move { api::finish(h.admin_list(r).await) }
        });
    }

    /// The item as a room shows it: its title and kind.
    async fn item_ref(&self, item_id: &str) -> ItemRef {
        match self.store.item_files(item_id).await {
            Ok(item) => {
                let episode = item.owner_kind == catalog::OWNER_EPISODE;
                let info = item.info;
                let title = if episode {
                    let code = format!("S{:02}E{:02}", info.season, info.episode);
                    if info.title.is_empty() {
                        format!("{} {code}", info.series_title)
                    } else {
                        format!("{} {code} - {}", info.series_title, info.title)
                    }
                } else {
                    info.title
                };
                ItemRef {
                    id: item_id.to_string(),
                    title,
                    kind: if episode { "episode" } else { "movie" },
                }
            }
            Err(_) => ItemRef {
                id: item_id.to_string(),
                title: String::new(),
                kind: "movie",
            },
        }
    }

    async fn user_ref(&self, cache: &mut BTreeMap<String, String>, id: &str) -> UserRef {
        if !cache.contains_key(id) {
            let name = match self.users.by_id(id).await {
                Ok(user) if !user.display_name.is_empty() => user.display_name,
                Ok(user) => user.username,
                Err(_) => String::new(),
            };
            cache.insert(id.to_string(), name);
        }
        UserRef {
            id: id.to_string(),
            name: cache[id].clone(),
        }
    }

    /// Whether `user` may see the item (the same rule `/playback` uses).
    async fn item_visible(
        &self,
        user_id: &str,
        is_admin: bool,
        item_id: &str,
    ) -> Result<bool, Failure> {
        let item = match self.store.item_files(item_id).await {
            Ok(item) => item,
            Err(catalog::Error::NotFound) => return Ok(false),
            Err(e) => return Err(Failure::internal(e)),
        };
        if is_admin {
            return Ok(true);
        }
        let library = match self.store.owner_library_id(&item.owner_kind, item_id).await {
            Ok(library) => library,
            Err(catalog::Error::NotFound) => return Ok(false),
            Err(e) => return Err(Failure::internal(e)),
        };
        self.access
            .allowed(user_id, &library)
            .await
            .map_err(Failure::internal)
    }

    async fn create(&self, request: Request) -> Result<Response, Failure> {
        let user = user_of(&request)?;
        let body: CreateBody = api::decode_json(request).await?;
        if let Some(item_id) = &body.item_id {
            if !self.item_visible(&user.id, user.is_admin, item_id).await? {
                return Err(Failure::Api(api::not_found(
                    "item",
                    item_id,
                    "no such item",
                )));
            }
        }
        let host_name = if user.display_name.is_empty() {
            user.username.clone()
        } else {
            user.display_name.clone()
        };
        let handle = self
            .registry
            .create(user.id, host_name, body.item_id, body.file_id, body.name)
            .await
            .map_err(|e| match e {
                CreateError::UserInRoom => Failure::Api(api::conflict(
                    api::ErrorCode::UserInRoom,
                    "you are already in a lounge room",
                )),
                CreateError::NoFile => Failure::Api(api::error(
                    api::ErrorCode::NoFile,
                    "the item has no playable file",
                )),
                CreateError::BadName(why) => Failure::Api(api::error(
                    api::ErrorCode::BadName,
                    format!("bad room name: {why}"),
                )),
                CreateError::Store(e) => Failure::internal(e),
            })?;
        Ok(api::write_json(
            StatusCode::CREATED,
            &Created {
                id: handle.id().to_string(),
                code: handle.code().to_string(),
                name: handle.snapshot_now().name,
            },
        ))
    }

    async fn list(&self, request: Request) -> Result<Response, Failure> {
        let user = user_of(&request)?;
        let mut names = BTreeMap::new();
        let mut out: Vec<(u8, ListEntryOut)> = Vec::new();
        for (handle, entry) in self.registry.list(&user.id).await {
            let snap = handle.snapshot_now();
            let members = handle.members().await;
            let (rank, join) = match entry.join {
                ListJoin::Invited => (0, "invited"),
                ListJoin::Open => (1, "open"),
                ListJoin::Locked => (2, "locked"),
            };
            let item = match &snap.item_id {
                Some(id) if entry.show_title => Some(self.item_ref(id).await),
                _ => None,
            };
            out.push((
                rank,
                ListEntryOut {
                    id: handle.id().to_string(),
                    name: snap.name,
                    host: self.user_ref(&mut names, &snap.host).await,
                    member_count: member_count(&members),
                    members: others(&members, &snap.host),
                    join,
                    full: entry.full,
                    item,
                },
            ));
        }
        out.sort_by(|a, b| (a.0, &a.1.name, &a.1.id).cmp(&(b.0, &b.1.name, &b.1.id)));
        Ok(items(out.into_iter().map(|(_, e)| e).collect()))
    }

    /// The users a host of the room can invite.
    async fn invitable(&self, request: Request) -> Result<Response, Failure> {
        #[derive(Serialize)]
        struct Invitable {
            id: String,
            name: String,
            own_access: bool,
        }
        let user = user_of(&request)?;
        let id = crate::http::path_value(request.extensions(), "id")
            .unwrap_or_default()
            .to_string();
        let handle = match self.registry.by_id(&id) {
            Some(h) if !h.is_closed() => h,
            _ => return Err(room_not_found()),
        };
        let snap = handle.snapshot_now();
        let members = handle.members().await;
        let host_like = members.iter().any(|m| {
            m.user_id == user.id
                && (user.id == snap.host || snap.acting_host.as_ref() == Some(&m.id))
        });
        if !host_like {
            return Err(room_not_found());
        }
        let everyone = self.users.list().await.map_err(Failure::internal)?;
        let mut out: Vec<Invitable> = Vec::new();
        for u in everyone {
            if u.disabled || u.id == user.id || members.iter().any(|m| m.user_id == u.id) {
                continue;
            }
            let own_access = match &snap.item_id {
                Some(item_id) => self.item_visible(&u.id, u.is_admin, item_id).await?,
                None => true,
            };
            let name = if u.display_name.is_empty() {
                u.username.clone()
            } else {
                u.display_name.clone()
            };
            out.push(Invitable {
                id: u.id,
                name,
                own_access,
            });
        }
        out.sort_by_cached_key(|i| (i.name.to_lowercase(), i.id.clone()));
        Ok(items(out))
    }

    async fn current(&self, request: Request) -> Result<Response, Failure> {
        let user = user_of(&request)?;
        let handle = self
            .registry
            .current(&user.id)
            .await
            .ok_or_else(room_not_found)?;
        let snap = handle.snapshot_now();
        Ok(api::write_json(
            StatusCode::OK,
            &Current {
                id: handle.id().to_string(),
                code: handle.code().to_string(),
                name: snap.name,
                item: match &snap.item_id {
                    Some(id) => Some(self.item_ref(id).await),
                    None => None,
                },
            },
        ))
    }

    /// Whether `user` used up their wrong codes for the window.
    pub(crate) fn code_limited(&self, user_id: &str) -> bool {
        let now = Instant::now();
        let mut misses = self.misses.lock().expect("lock");
        let list = misses.entry(user_id.to_string()).or_default();
        list.retain(|t| now.duration_since(*t) < CODE_WINDOW);
        list.len() >= CODE_ATTEMPTS
    }

    /// Counts a wrong code against `user`.
    pub(crate) fn code_missed(&self, user_id: &str) {
        let mut misses = self.misses.lock().expect("lock");
        misses
            .entry(user_id.to_string())
            .or_default()
            .push(Instant::now());
    }

    pub(crate) fn rate_limited() -> Failure {
        Failure::Api(
            api::error(
                api::ErrorCode::RateLimited,
                "too many wrong codes, try again later",
            )
            .with_retry_after(CODE_WINDOW.as_secs() as i64),
        )
    }

    async fn by_code(&self, request: Request) -> Result<Response, Failure> {
        let user = user_of(&request)?;
        let code = crate::http::path_value(request.extensions(), "code")
            .unwrap_or_default()
            .to_string();
        if self.code_limited(&user.id) {
            return Err(Self::rate_limited());
        }
        let handle: RoomHandle = match self.registry.by_code(&code) {
            Some(h) if !h.is_closed() => h,
            _ => {
                self.code_missed(&user.id);
                return Err(room_not_found());
            }
        };
        let snap = handle.snapshot_now();
        let members = handle.members().await;
        let mut names = BTreeMap::new();
        Ok(api::write_json(
            StatusCode::OK,
            &Preview {
                id: handle.id().to_string(),
                name: snap.name,
                host: self.user_ref(&mut names, &snap.host).await,
                member_count: member_count(&members),
                item: match &snap.item_id {
                    Some(id) => Some(self.item_ref(id).await),
                    None => None,
                },
            },
        ))
    }

    async fn admin_list(&self, _request: Request) -> Result<Response, Failure> {
        let mut names = BTreeMap::new();
        let mut out = Vec::new();
        for handle in self.registry.all() {
            let snap = handle.snapshot_now();
            let mut members: Vec<AdminMember> = Vec::new();
            for m in handle.members().await {
                match members.iter_mut().find(|x| x.user_id == m.user_id) {
                    Some(x) => x.connected |= m.connected,
                    None => members.push(AdminMember {
                        user_id: m.user_id,
                        name: m.name,
                        connected: m.connected,
                    }),
                }
            }
            out.push(AdminEntry {
                id: handle.id().to_string(),
                name: snap.name.clone(),
                code: handle.code().to_string(),
                host: self.user_ref(&mut names, &snap.host).await,
                item_id: snap.item_id.clone(),
                access: match snap.settings.access {
                    Access::Open => "open",
                    Access::Closed => "closed",
                    Access::Hidden => "hidden",
                },
                phase: wire::phase_name(&snap.phase),
                members,
            });
        }
        Ok(items(out))
    }
}
