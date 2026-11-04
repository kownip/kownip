# KOW design discussion

A running list of topics to go through. Nothing here is decided. Each topic
records the current leaning, the alternatives, and anything that conflicts with
another topic. `SPEC.md` is the draft that follows from these, and it changes as
topics are settled.

Status: `open` (not discussed), `leaning` (a direction, not agreed), `agreed`.

## How to use this

- Add new ideas as topics or as notes under an existing topic.
- When an idea conflicts with another topic, write it under **Conflicts**
  rather than picking a side.
- Mark a topic `agreed` only when the user says so.

## A. Scope and architecture

### A1. KOW's scope: admin only, or admin plus viewing (agreed 2026-10-29)
- Agreed: viewing (browse, detail, player) is built inside this repo, not in a
  separate `nip-webapp`. That project was dropped before any code existed. All
  admin features stay behind an admin gate under `/admin`. See section H.
- Earlier leaning (superseded): admin layer only, viewing in `nip-*`.
- `nip-*` still names any future non-browser clients (TV, native).
- Conflicts: A6 (the dashboard and Seerr-style discovery blur the line), F4
  (the name says operations).

### A2. KOW is a front end with no server logic (leaning)
- Leaning: every action is a call to a moss admin API. KOW fakes no logic.
- Alternatives: a thin backend-for-frontend (BFF) owned by KOW.
- Conflicts: A6, C2 (a BFF might be the easiest place to aggregate).

### A3. KOW edits policy, `nip-*` submits requests (leaning)
- Leaning: KOW configures how a request is handled (allowed, codec, release,
  protocol). `nip` users submit requests. Moss applies the policy.
- Open: what exactly counts as policy versus a request-time choice.

### A4. Admin API and user API are separate surfaces (leaning)
- Leaning: separate authorization, so a `nip` token can never reach an admin
  endpoint.
- Open: separate services or one service with scopes.

### A5. Where the acquisition engine lives (open)
- Options: inside moss, or a service beside it.
- Why it matters: it decides what the admin API fronts.
- Related: porting the starr stack (see F2).
- Third option added: run the real starr apps for now and put the moss admin API
  on top of their APIs, replacing them later.
- Suggested (leaning): a separate project that moss imports as a library, with
  a small defined interface. Moss is then the only thing KOW talks to, and the
  admin API fronts moss. The same code could later run as its own process if
  needed.
  - Why: acquisition stays testable and replaceable without growing moss, and
    a crash in it need not take playback down if it is later split out.
  - Cost: an interface to design and keep stable between two repos; needs the
    two to be buildable together (depends on moss's language, not checked yet).
  - Open: whether the engine owns its own database or moss owns the state.
- User's call: go ahead with a separate Go module, named with the `moss-`
  prefix. The user likes `moss-forage`. Other candidates were `moss-spore`,
  `moss-acquire`, `moss-harvest`. Still `leaning` until the user says `agreed`.
- Splitting forage further (leaning): one repo and one Go module, with the
  parts as separate packages behind interfaces. Likely seams: indexers and
  sources, download clients, release decision (quality profiles), importer
  (naming and moving files), and one package per media type on top of a shared
  core (as sonarr, radarr and lidarr do).
  - Split into separate modules only for a concrete reason: a different release
    cadence, reuse outside forage, or licensing.
  - Licensing is the likeliest reason (F2): any code derived from GPL starr
    projects could sit in its own module so the licence boundary is clear.
    Verify the licences first.

### A7. On-demand byte source, possibly WebDAV, in forage (open)
- Idea (from the user): forage could include a WebDAV engine, so that when vod
  reads a file that is not downloaded yet, forage fetches the bytes on demand
  and feeds them to vod.
- Suggested (leaning, not agreed):
  - The core is a range-readable source with on-demand fetch (in Go terms, an
    `io.ReaderAt`-like interface), a package inside forage. WebDAV, or plain
    HTTP range, is a thin adapter over it.
  - If vod runs in the same process, use the interface directly. If vod is a
    separate process or machine, a wire protocol is needed, and WebDAV or HTTP
    range requests are reasonable choices. Check how vod reads files today.
  - Needs a cache with limits, and a policy for what happens when the fetch is
    slow or fails mid-stream.
- Parked (user's call): the first source in mind is NZB (usenet), not torrents.
  Design later, not part of the initial scope.
- Concerns:
  - Seeking: players and probes read the end of a file (MP4 index) and jump
    around. A source must serve arbitrary byte ranges. This depends on the
    source type (usenet is addressable by article, torrents need piece
    prioritisation), and archives (RAR) complicate it. Check when designing.
  - Scanners and the media inspector (B5) must not trigger downloads just by
    reading a file. Needs a "metadata only, do not fetch" mode.
  - Latency and stalls: the first byte may be seconds away. Playback clients
    need a state for "fetching".
  - Disk and bandwidth use are now driven by viewers, not by admins.
- KOW's part: cache size and retention, on-demand on or off per library, and
  which sources may be read on demand. These are policy (A3).
- Conflicts: A5 (forage was framed as acquisition, this adds serving), A1 (a
  viewer's action now causes acquisition), B3 (a library item may exist before
  its file does).

### A6. Dashboard and aggregation (leaning)
- Leaning: aggregate in moss and expose one dashboard endpoint. KOW renders.
- Alternatives: the browser queries several sources; a BFF aggregates.
- Conflicts: A2.
- Finding (updated 2026-10-28): moss implements `GET /api/v1/admin/dashboard`
  (spec 0.6.0): health, server version and uptime, libraries with per-library
  counts, jobs and activity, with failed sections listed in `unavailable`. KOW
  renders it in one call. Still missing in moss: resource figures (disk),
  library size, metadata provider state and active streams. The mapping and the
  requests to moss are in `API.md`.

## B. Features

### B1. Request policy (open)
Allow or deny per user or role, release selection, approval rules.

### B2. Acquisition configuration (open)
Quality profiles, indexers and sources, download protocols and clients.

### B3. Library and metadata (open)
Library roots, scanning, formats and versions, metadata sources (TMDB, TVDB),
matching, and metadata scrubbing.

### B4. Users and auth (open)
KOW is the UI for users, roles and permissions. Moss owns authentication.
- Open: does moss already have an auth or user model?
- Finding (phase 1): still no. Every request is the user `local`. The moss spec
  declares placeholder `adminToken` and `userToken` bearer schemes and tags
  every operation by surface, but nothing enforces them. KOW must not treat
  the tags as protection. Only `/video/` carries a real credential (a signed
  token). The first slice runs open, for localhost or a trusted network.

### B5. Media inspector (leaning)
Always available to admins. Per-file detail and a debug playback tool.

### B6. Developer tools (open)
Opt-in, for contributors. May draw on `moss-debug-client` and `vod-debug-player`.
- Open: enabled by build flag, config setting or role; in KOW or a separate
  contributor build.
- Conflicts: A1 (playback in the admin tool), B5 (where the line sits).

## C. Contract and workflow

### C1. Features go through the contract (leaning)
- Leaning: a feature may start from the UI, but its endpoint is written into the
  API spec and mocked before KOW builds against it.
- Alternatives: API first, always; UI first with no mock.

### C2. API spec: location and format (open)
- Options: OpenAPI (or similar) in the moss repo, or its own repo.
- Related: generated typed clients shared by KOW and `nip-web`.
- Finding (subagent read of `moss`, partial, not every handler checked): moss
  has no API spec today. No OpenAPI, protobuf or JSON schema, and no generator.
  Routes are hand-written Go stdlib `net/http`, about 30 endpoints, registered
  in `internal/server/server.go` and per package `Routes(mux)`. The only
  contract-like doc is `docs/vod-contract.md`, which covers `vod`, not moss's
  own API. Module: `github.com/kownip/moss`, Go 1.26.2.
- Existing endpoints useful for a dashboard: `GET /healthz`, `GET /metrics`
  (Prometheus text), `GET /api/v1/jobs`, `GET /api/v1/activity`, and
  `/api/v1/libraries` with scan and metadata refresh.
- Auth: none. Every request is the user `local` ("no accounts yet").
- Implication: the spec does not exist, so writing it is the first work, and
  the repo it lives in (moss or its own) is still open.
- Update (phase 1): the moss agent wrote a first spec, uncommitted at the time
  of writing: `api/openapi.yaml` in the moss repo, OpenAPI 3.1, hand-written,
  `info.version` 0.1.0, 32 routes, each tagged `admin`, `user` or both. A moss
  test fails when registered routes and the spec disagree. So the spec lives in
  moss (the first option above), with a typed-client question still open. Moss
  has no git tags and no CI yet; `oasdiff` is documented as an optional check.
- Pin method (leaning, not agreed): keep a copied spec file in KOW (for
  example `api/moss-openapi.yaml`) plus a one-line record of the pinned
  `info.version` and the moss commit it came from.
  - Why: moss has no tags to fetch, so a fetch script has nothing stable to
    point at; a submodule drags the whole Go repo into a front-end repo for one
    file. A copy is reviewable in a KOW diff, so a contract change shows up in
    the same pull request as the screen change.
  - Cost: the copy can go stale. A small sync script (copy from a local moss
    checkout, update the record) keeps it honest. Revisit a tagged fetch once
    moss tags releases.
  - Alternative: fetch a tagged version by URL, once moss tags exist.

### C3. Design process (leaning)
Order: admin tasks, then information architecture, then a contract sketch per
area, then low-fi wireframes of the hardest pages, then the stack, then one thin
vertical slice.
- Open: which tasks are first, and who the first user is (the owner, or a
  newcomer).

## D. Deployment and packaging

### D1. Standalone versus microservices (leaning)
- Leaning: one contract, two packagings. Standalone embeds the KOW bundle in
  moss on the same origin. Docker runs KOW as its own static container behind a
  proxy.
- Open: whether the embed works with how moss is built and released.

### D2. KOW reads its API URL at runtime (leaning)
- Leaning: a relative `/api` default, overridable. No per-deployment builds.
- Conflicts: D1 if KOW and the API end up on different origins (CORS, cookies).

### D3. Configuration from the outside (leaning)
Environment variables or a config file can fully configure an instance and skip
the wizard.
- Open: the format, and which wins if the wizard and the file disagree.

## E. First-run setup

### E1. Setup state lives in moss (leaning)
KOW asks a bootstrap endpoint whether the instance is initialized and shows the
wizard or login. Setup endpoints refuse all calls after completion.

### E2. Protecting the first-run window (open)
- Options: a one-time token printed in the moss logs, localhost-only until an
  admin exists, or an environment variable in Docker.
- Leaning: the token.

### E3. Wizard design (leaning)
- Resumable, server-saved steps.
- Small required minimum: admin account, one library path, system check.
- Everything else is skippable and configurable later.
- A Test button per external dependency, run by moss.
- A server-side directory browser for library paths.
- Container-side paths shown clearly in Docker.
- A system-check step for the parts in a split deployment.
- Open: what belongs in the required minimum.

### E4. First slice to build (leaning)
Setup status, create admin, add library, end to end. It exercises bootstrap,
the token, the directory browser, KOW routing and the packaging.
- Revised (user's call, leaning): start with the admin dashboard instead (see
  A6). Moss has no users or authentication yet, so setup, login and user
  management wait until moss has them.
- The earlier slice is kept above as the candidate once moss has auth.
- Finding (phase 1): the dashboard slice is read-only. The spec offers enough
  for health, libraries with last scan time, jobs and recent activity today.
  Item counts and resource figures need moss work (see `API.md`). Scan and
  refresh buttons are write calls; whether they belong in the first slice is
  the user's call.
- Conflicts: A6 and B4 (a dashboard with no auth is open to whoever can reach
  it; fine on localhost or a trusted network, not beyond), E1 (no setup state to
  read yet, so the dashboard cannot be gated by "initialized").

## F. Cross-cutting

### F1. Debug tools boundary (open)
Related to B5 and B6.

### F2. Porting the starr stack (open)
- The plan: port each starr project to build a base, then integrate into moss.
- Open: license check before copying anything (as far as I know, Sonarr and
  Radarr are GPL-3, so verify). Treat the ports as behavioral reference rather
  than line-by-line translations.
- Related: A5.

### F3. Stack for KOW (decided)
Front end only. Decided by the user: React, TypeScript and Vite, with plain CSS
(variables, no Tailwind, no component library). Output is a static `dist/` for the
two packagings (D1); the API URL is read at runtime (D2). Alternative that was
considered: Svelte 5 with Vite. Open under this: whether there is an OpenAPI
description of moss to generate types and run a mock from (see SPEC.md).
- Update: the spec exists and is pinned in `api/` (C2). `web/` is scaffolded with
  types generated from it (`npm run gen:api`); typecheck, lint, tests and build
  pass. A hash router and Vite `base: ./` let `dist/` work under any path.

### F4. Naming (agreed for now)
KOW = Kownip Operations Webportal. NIP = Network Interface for Playback. The
`S` for a possible `KOWS` is undecided.

## G. Multi-server connectivity

Raised because of the microservice idea (D1). A server may talk to another
server, on the same network or remote. Nothing here is decided.

**Parked (user's call).** This whole group is out of the major implementation
for now. It is too complicated to work on yet. Keep it in mind while designing
the rest, but do not design for it or build any of it. Revisit later. Topics
G1 to G13 stay as written.

Cheap things to keep in mind so the door stays open (not requirements):
- Read the API base URL at runtime (D2), as already planned.
- Keep setup state and users behind moss's API, not baked into KOW (A2, E1).
- Do not assume there is only ever one server in KOW's data model or routes.

### G1. Which connection is needed first (open)
Three possible meanings, not yet picked between:
1. KOW to a remote moss (an admin managing a server on another network).
2. Moss to its own parts on other machines (engine, VOD transcoding, a download
   client on separate hosts).
3. Moss to another moss (federation, possibly different owners).
- Guess, unconfirmed: 2 or 1 first. 3 is a much bigger problem (identity and
  trust across owners) and may be a later, separate topic.
- User's answer (leaning): option 3. One moss connects to another so libraries
  can be aggregated (movies in moss-1 shown together with movies in moss-2).
  See G8. Options 1 and 2 are not ruled out.
- Related: D1, A5.

### G2. Service identity and pairing (open)
- Service-to-service identity: shared secret, per-node keys, or mTLS. Rotation.
  How user identity travels across hops.
- Pairing flow: a Plex-style claim code or one-time token to join a node.
- SSRF risk: a Test button (E3) makes moss call an admin-supplied URL, so moss
  needs an allow/deny policy for targets.
- If KOW is remote, the admin API is exposed to the internet: TLS, rate
  limiting, maybe a second factor.
- Conflicts: E2 (the setup token and node pairing are two one-time-secret
  flows; one mechanism or two).

### G3. Browser-direct versus proxied (open)
- Direct: the remote must be reachable from the user's device. No extra hop.
- Proxied (through the local moss or a proxy): adds a hop, costly for streaming
  but fine for admin calls.
- Cross-origin: CORS, cookies, mixed content (HTTPS KOW calling an HTTP server),
  self-signed LAN certificates.
- NAT and firewalls: port forwarding, reverse proxy, outbound tunnel. mDNS
  discovery does not cross networks.
- Conflicts: D2 (the relative `/api` default assumes one origin).

### G4. Path mapping between machines (open)
- A download client and the library may see the same files at different paths.
  A notorious starr-stack pain.
- The directory browser (E3) must target a specific node.
- Moving files between nodes.
- Suggested early: a single path-mapping layer in moss, not scattered per
  feature.
- Conflicts: E3 (the browser and container-side path display assume one host).

### G5. Failure handling and version skew (open)
- Partial failure: a "node offline" state in aggregated views.
- Idempotency for repeatable calls such as "start this download".
- Contract version skew between nodes: API versioning and capability
  negotiation.
- Conflicts: A6 (the dashboard endpoint must survive an unreachable node and
  say which part is missing), C2 (versioning belongs in the spec).

### G6. Source of truth for configuration (open)
- With config spread across machines, "this instance is initialized" gets
  ambiguous: per node, or for the whole cluster.
- Conflicts: E1 (setup state lives in moss), D3 (which wins, file or wizard,
  per node).

### G7. Operations across nodes (open)
- Correlation IDs and tracing across nodes.
- The debug portal (B5, B6, F1) spanning nodes.
- User identity across servers (federation, only if G1 option 3).

### G8. Federation by negotiation between two moss instances (leaning)
- Idea: moss-1 opens a connection to moss-2. The admin of each server goes
  through a negotiation: what the other side may read or write, and what level
  of auth the other side's users get.
- Suggested shape, not agreed:
  - Mutual consent: a link exists only when both admins accept. Either side can
    narrow or revoke at any time.
  - Each side sets its own grants. The effective permission is the intersection.
  - The peer is a principal on the granting side, with a role and a cap. Users
    are not copied or trusted across servers; the granting side maps "users of
    peer X" (or named users) to a local role.
  - Start read-only: browse and stream. Writes (for example "ask the peer to
    fetch this") come later, as requests, not direct edits.
  - Aggregated libraries are references to the peer's items, deduplicated by
    external IDs (TMDB, TVDB). The peer's items are marked as remote and offline
    when the peer is unreachable.
- Open: stream direct from the peer or through the local moss (G3); bandwidth
  limits; audit log of what the peer did; the legal side of sharing media is
  the admins' responsibility.
- KOW's part: invite and accept, the grants editor, link status, audit log.
- Conflicts: A4 (a third API surface, moss-to-moss, besides admin and user),
  B3 (the library model assumes local items), B4 (users and roles now include
  peers), A6 (aggregated libraries versus the aggregated dashboard).

### G9. Cluster with a control plane instead of a mesh (open)
- Idea: like Kubernetes, nodes are either control or worker. The control node
  owns all admin functions and the only authentication. Workers are told what
  to do. No negotiation between peers. Optionally several control nodes that
  share the same users.
- Fits: one owner running several machines (G1 option 2, and option 1 with a
  remote control node). Joining a worker is a pairing flow (G2), once.
- Does not fit: servers with different owners (G1 option 3). Each owner will not
  hand their admin functions and users to someone else's control node, so
  negotiation (G8) is still needed there.
- Several control nodes mean agreeing on shared state (consensus, as etcd does
  for Kubernetes) or a shared database. That is a large cost. A single control
  node, with a documented backup and restore, is the cheaper start.
- Possible combination: a cluster is one "server" to the outside, and G8
  federation links clusters, not nodes.
- Helps: E1 (one place holds setup state), G6 (one source of truth), B4 (one
  user database), A6 (the control node aggregates).
- Conflicts: G8 (cluster versus mesh, or both at different layers), A2 (the
  control node is where server logic concentrates), D1 (standalone must still
  work as a cluster of one).
- User's leaning (still parked): the cluster over the mesh.
  - Setup asks: standalone, or join a bigger server (a cluster). This is a
    fork in the wizard (E3).
  - An existing standalone server can later join a cluster.
  - One control head. No quorum for now (G11 stays later).
  - Recommended: a head with no libraries, on a VPS or another always-on
    machine, so the control plane does not depend on a home machine.
- Notes on that, not agreed:
  - Joining an existing server: Proxmox demands an empty node. Here the
    server keeps its libraries but gives up its own users and settings to the
    head. The wizard must say so before the join.
  - Workers behind home NAT can connect out to the head, so only the head
    needs a public address (G3).
  - Streaming: the head should only coordinate (auth, catalog, routing).
    Media bytes flow from the worker to the viewer, or the VPS pays all the
    bandwidth. Direct needs the worker reachable by viewers; otherwise a relay.
  - The head is a single point of failure. Needs backup and restore, and a
    defined behavior for workers while the head is down (keep serving what
    they have, refuse config changes).
  - A joined worker needs a defined way to leave (G10).
- Conflicts (new): E3 (setup now forks), E2 (join token and first-run token),
  B3 (the catalog is split between head and workers).
- Making leaving possible (from the user, leaning, parked):
  - Snapshot on join: the joining server saves its users and settings as they
    were, so it can revert if it leaves.
  - Home node: each user registration is linked to the node it was made on.
- Notes on that, not agreed:
  - A snapshot alone goes stale. Users, passwords, requests and history created
    after the join are not in it, so a plain revert loses them.
  - A home node on every user fixes that: leaving takes out the users whose
    home is this node, including new ones, plus their data. The snapshot stays
    as a safety net for settings and for undoing a bad join.
  - A user has one home node. Moving it is an explicit transfer.
  - A user from another node who used this node's library loses access when
    this node leaves, and the wizard should say so.
  - Registration needs to know the home node: an invite or sign-up link that
    names the node, or the head assigns one. Open which.
  - The snapshot holds password hashes, so it is stored on the node itself,
    protected, and is deletable by its admin.
- Conflicts (new): B4 (the user model gains a home node), G6 (users have one
  source of truth, but they belong to a node).

### G10. Negotiate once, then join into one cluster (open)
- Idea (from the user): two servers with different owners negotiate (users,
  permissions and so on), and the result is a single cluster (G9). After that,
  clusters cannot be joined to clusters. A server joins a cluster, never the
  reverse.
- What it adds over G8: after joining there is one control plane and one user
  database. No ongoing peer-to-peer negotiation.
- Questions it raises:
  - Which control node survives? A standalone server is a "cluster of one"
    (G9, D1), so by this rule one of the two must become a worker. The owner of
    that one gives up control, unless the cluster has several admins with equal
    rights (co-owners).
  - User merge: name and email collisions, role mapping, and what each owner's
    users may see. The negotiation must produce a written mapping.
  - Leaving: can a node leave and take its own library and its own users? Once
    users are merged this is hard, and a split needs a defined export.
  - Trust: the control node can read and change everything on workers, so
    the owner of a worker trusts the control node's admins fully.
  - The rule "clusters never merge" is simple but strict: two existing clusters
    (each with several nodes) can never combine, even if both owners agree.
- Compared with G8: G8 keeps both servers independent and the link is
  reversible; G10 is one-way. They could both exist, as "link" (stay
  independent) and "join" (become one).
- Levels of joining (from the user, leaning): a server may *link* (it shares its
  libraries and stays independent, G8) or *join* (it becomes a worker in the
  cluster). Possible third level: join as a control member with a vote (G11).
  Ladder: none, link, join as worker, join as control member.
- Conflicts: G8 (stay independent versus merge), D1 (is a standalone server a
  cluster of one, or not a cluster at all), B4 (two user sets become one).

### G11. Quorum, Proxmox style (open)
- Idea (from the user): like Proxmox, a cluster of three or more control
  members that agree by majority (quorum).
- How Proxmox works, as far as I know (verify): all members are equal, not
  control versus worker. Config is replicated to every member. With less than a
  majority, config becomes read-only. Two members need a tie-breaker (a small
  third vote). A node must be empty to join, which matches "servers join
  clusters".
- Fits: removes the single control node as a point of failure (the weakness of
  G9). Gives a natural home for co-owners (G10): each owner's server is a vote.
- Costs: consensus is hard to build and test. Needs 3+ members for real fault
  tolerance. Members must be on a reliable, low-latency network, which a
  cross-site cluster between different owners often is not.
- Suggested: design the control state behind one interface so a single control
  node now can become a quorum later. Do not build consensus first.
- Conflicts: G9 (Kubernetes-style control versus worker, versus Proxmox-style
  equal members), A2 (consensus is server logic, in moss), D1 (a cluster of one
  has no quorum to speak of).

### G12. User scope on a link (open)
- Question (from the user): when two servers are linked, how is a remote user
  kept out of private libraries (for example personal photos and videos)?
- Suggested shape, not agreed:
  - Default deny. A library is private. Nothing is visible to a link until its
    owner shares that library.
  - The owner's moss enforces access, never the viewer's moss. The peer only
    gets answers the owner allows.
  - Three layers, and the effective access is the intersection: (1) which
    libraries the link may see, (2) which of the peer's users or groups may use
    the link, (3) per-library or per-item rules on the owner's side. Deny wins.
  - A hard "private" class (personal media) that cannot be shared by accident:
    it needs a separate, explicit unlock.
  - Hidden means hidden: no names, counts, search hits or dashboard numbers
    leak from a library the peer cannot see.
  - The peer vouches for its users ("alice of moss-1"). The owner maps them to a
    local role, ideally by group, and does not accept the peer's own roles. A
    compromised peer is limited to what the link grants.
  - A peer user's own token is never forwarded. The link has its own credential
    plus an "acting for" user ID that the owner checks.
  - Revoking takes effect at once. Aggregated items are references (G8), so
    there is little cached data to purge.
  - An audit log of what each peer user browsed or streamed.
- KOW's part: a Sharing panel on each library (private by default), a "view as
  peer user" preview, and the audit log.
- Open: per-item rules (labels or tags) or library and folder level only;
  whether groups are defined on the owner's side or come from the peer.
- Conflicts: B4 (roles now include remote users and peers), B3 (library
  settings need a sharing property), A3 (policy now covers what peers may
  request as well).

### G13. Who is admin on a link (open)
- Question (from the user): who administers each side, one admin per server, and
  what if one person administers all three servers?
- Suggested shape, not agreed:
  - Admin is per server. A link never grants admin rights across it. The
    moss-to-moss surface (G8) has no admin endpoints at all, so a peer cannot
    become admin by any grant.
  - Every library has one owning server. Only that server's admins change its
    sharing (G12).
  - The same person on three servers has three separate accounts, one per
    server. No trust is created between the servers by that fact.
  - For convenience KOW can hold several server connections and switch between
    them (G1 option 1). Each connection has its own login. No shared identity
    and no extra trust needed.
  - One login across servers is what a cluster join (G10) gives, with shared
    users. That is a deliberate step up, not a side effect of linking.
  - Finer roles on a server: owner (can unlink and delete), admin, and a
    library admin limited to chosen libraries, so a helper can manage one
    library without touching links.
  - Both sides of a link must accept it (G8), even when the same person holds
    both. That person approves twice, once per server, and the audit log shows
    it.
- Open: whether the owner role is a single person or several (co-owners, G10);
  whether KOW stores the list of servers per browser or per account.
- Conflicts: B4 (roles now include owner and library admin), G1 (the multi
  server KOW is option 1 as well), A2 (a server list stored per account is
  state, and KOW has no server logic).

## H. Viewing client and repository layout

Added 2026-10-29 after the `nip-webapp` project was folded into KOW.

### H1. Two apps and a shared library (agreed 2026-10-29)
- Separate the client (viewing) from the admin pages in endpoints and in the
  file structure. Chosen: npm workspaces rooted at the repo root:
  `apps/app` (the client, served at `/app/`), `apps/admin` (served at `/admin/`)
  and `packages/shared`. Each app folder is named after its URL prefix. The old
  `web/` source folder is dissolved (agreed 2026-10-29).
- Each app builds to its own `dist`, served by moss at `/app/` (client) and
  `/admin/` (admin). `/` redirects to `/app/`. One `moss_session` cookie covers both (`AUTH.md`).
- `packages/shared` holds the common components (Glass, Drawer, Fields, Menu,
  ConfirmDialog, AuthCard, PosterGrid, ProgressBar), the API client, auth,
  tokens and prefs, behind an explicit export surface.
- The boundary is the package graph: `client` never lists `admin` and the
  reverse. Player libraries (hls.js, subtitle renderer) are dependencies of
  `client` only.
- Open: whether a root script orders builds by hand or a task runner is added
  (leaning: a plain root script, no Turborepo or Nx).
- Conflicts: F3 (today's `web/` is one app and moves), D1 (two `dist`s to
  package and embed, not one).

### H2. Admin gate and URLs (agreed 2026-10-29)
- Everything that operates the server sits under `/admin`. Non-admins get the
  client only. `/admin/` for a non-admin keeps the "Admins only" screen, and
  the real lock stays the server's 403 on `/api/v1/admin/*`.
- `AUTH.md` changes in one place: the "Admins only" rule now belongs to the
  admin app, not to the whole of KOW.
- The client gets a prefix too: `/app/` (agreed 2026-10-29; first `/web/`, as
  Jellyfin and Plex use, then renamed by the user). That frees `/` for moss (a redirect now, maybe a status page later)
  and leaves room for another client under its own prefix. moss redirects `/`
  to `/app/`, and `/app` to `/app/` (as for `/admin`) so relative asset paths
  resolve.
- The app folders match the URL prefixes: `apps/app` is served at `/app/` and
  `apps/admin` at `/admin/`. There is no top-level `web/` source folder any more.

### H3. Router for both apps: hash (agreed 2026-10-29)
- Both the client and the admin app use the hash router, as `web/` does today.
  Client URLs look like `/app/#/title/123`, admin URLs like `/admin/#/jobs/7`.
- Why: the user does not care about clean URLs for an interactive app, and
  Jellyfin web and Plex web both use hash URLs under a path. Hash needs no
  moss fallback, no exclusion list, no absolute base and works under any path,
  so `base: ./` stays.
- Rejected: History API for the client (clean URLs such as `/title/123`, but an
  `index.html` fallback in moss, an absolute base `/`, a container fallback
  rule, and a fixed mount point).
- Revisit only if clean URLs start to matter; switching the client before
  release is cheap. moss Phase 5 expected History API routes, so that plan
  needs updating (a moss-side note, not done here).
- Still to do: moss should redirect `/admin` to `/admin/` and `/app` to
  `/app/` so each app's relative asset paths resolve.

### H4. Viewing screens, carried over from the dropped nip-webapp (open)
- Order: sign-in, Home (continue watching, then recently added per library;
  agreed), library grid, title detail (movie, series with seasons), episode
  list, player, search, account (change password).
- Search is per-library `q` until moss has a global endpoint. Sort and filter
  (genre, year) and cast and crew need moss changes; mark them in
  `MOSS-REQUESTS.md` rather than assume.
- A user with no library grants sees an explicit empty state. A disabled user
  cannot be told apart from a wrong password (moss answers one 401).
- Requests are not in v1; leave room in navigation.
- Desktop-first, tablet-OK; no hover-only controls; phone and TV out of scope.
- Tokens: the client uses KOW's tokens, with the artwork leading and quieter
  chrome than the admin pages.

### H5. Player and subtitles (open, subtitles agreed)
- moss returns `{url, expires_at}` from `POST /items/{id}/playback` and picks
  direct play, remux or transcode from the client's profile. The player sends
  an honest profile (hls.js, codecs the browser plays).
- Links last 6h and are not refreshable; the player starts playback again near
  expiry.
- Progress: `PUT` on pause and close plus a periodic tick; silent resume with
  start over.
- Subtitles (agreed): client-side rendering for both ASS (WASM renderer, JASSUB
  is the candidate) and PGS (JS renderer). Burn-in is a fallback. Spike both
  against real files before the player is built.
- Open: quality picker, audio and subtitle menus, shortcuts, fullscreen,
  picture-in-picture, autoplay next (after v1).

### H6. One app, with the admin portal as a lazy-loaded package (agreed 2026-11-01)
- Supersedes the two-bundle part of H1 and the `/admin/` prefix of H2. KOW is one web app at `/app/`;
  the admin portal lives at `/app/#/admin/...` (hash routes, as H3). `/admin` becomes a redirect to it.
- The portal stays a separate workspace package, `packages/admin` (`@kow/admin`), consumed as source,
  and is loaded with a dynamic `import()`, so it is its own chunk and a viewer never downloads it. The
  boundary is one-way: the app loads admin lazily and admin never imports the app. Shared is unchanged.
- Why: one dev server and one origin, no cross-app links by port, a single `index.html` and
  `config.json`; the cost of the old split (two bundles, two mounts) was larger than what it protected.
- Admin CSS is scoped to `html[data-app="admin"]`, set while the portal is mounted, so none of its
  global rules reach the client screens.
- Sign-in is the app's one page for everyone; the portal still gates itself (`RequireAuth admin`)
  and hosts first-run setup at `#/admin/setup`.

## Conflicts log

Add entries as they come up.

- A1 versus F4: the name stands for an operations portal, but it now holds the
  viewing client too.
- H1 versus F3 and D1: `web/` is one Vite app and one `dist` today; it becomes
  three packages and two `dist`s, and the embed in moss must serve both.
- H2 versus `AUTH.md`: non-admins are shut out of all of KOW today; they must
  now reach the client and only be shut out of `/admin`.
- H2 versus moss Phase 5: moss planned the viewing client at `/`; KOW serves it
  at `/app/` and redirects `/` there, so moss needs two mounts and a redirect.
- H3 versus moss Phase 5: moss planned History API routes for the viewing
  client; KOW uses hash routes for both apps, so moss serves two static
  entries and needs no route fallback.
- H6 versus H1, H2 and `MOSS-REQUESTS.md` 17: one bundle and one mount (`/app/`)
  now, with `/admin` redirecting to `/app/#/admin/`.

- A2 versus A6: no server logic in KOW, but aggregation needs a home.
- A1 versus B5/B6: a viewing-free KOW, but an admin tool that plays files.
- D1 versus D2: a same-origin embed, but a separate container may not be.
- G3 versus D2: a relative `/api` default, but a remote server is a different
  origin (CORS, cookies, mixed content).
- G6 versus E1: setup state lives in moss, but with several nodes "initialized"
  is ambiguous.
- G5 versus A6: one aggregated dashboard endpoint, but a node can be offline.
- G2 versus E2: a one-time setup token and node pairing are similar flows; one
  mechanism or two.
- G4 versus E3: the directory browser assumes one host; with several nodes it
  must target one.
- G8 versus A4: admin API and user API are two surfaces, but a peer is neither.
- G8 versus B3/B4: library and user models assume one owner and local items.
- E4 (dashboard first) versus B4/E1: the first slice has no auth and no setup
  state, because moss has neither yet.
- G13 versus A2: KOW switching between servers needs a stored server list,
  which is state; per browser keeps KOW logic-free, per account does not.
- G12 versus B3/B4: library and user models assume local items and local users;
  a link adds a sharing property and remote users.
- G11 versus G9: control and worker roles versus equal members with a quorum.
- G10 versus G8: merge into one cluster (one-way) versus stay independent and
  linked (reversible).
- G10 versus D1/G9: "a standalone server is a cluster of one" clashes with
  "servers join clusters, clusters never join": the joining server must demote.
- G9 versus G8: a cluster (one owner, control plane) and a federation
  (several owners, negotiation) solve different problems; one, the other, or
  both layered.
- C2 (spec in moss) versus A2/C1: the spec is moss-owned and KOW copies it, so
  KOW cannot add an endpoint by itself; each new screen needs a moss change
  first, or a `proposed` entry that moss accepts.
- B4 versus the moss spec: the spec tags operations `admin` and `user`, which
  reads like access control, but auth is not enforced, so the tags protect
  nothing until moss has accounts.

## Ideas parking lot

Unsorted ideas from brainstorming go here before they become topics.

- Generate a typed client from the pinned spec instead of hand-writing one
  (relates to C2 and F3). Wait for the stack choice.
- A `/api/v1/system` endpoint with version, uptime and build info, so KOW can
  show which moss it talks to and warn when the pinned spec is older (C2).
