--------------------------- MODULE LibraryAccess ---------------------------
(* Models per-user library permissions end-to-end across:
 *   - kow/apps/app/src/admin/pages/UserModal.tsx (Account + Library access tabs)
 *   - crates/accounts/src/access/mod.rs (access_grants + Change::{access, library})
 *   - crates/acquisition/src/http.rs (title_acquisition resolve_title guard)
 *   - crates/catalog/src/, crates/search/src/, crates/playback/src/
 *   - src/server/events.rs (Feed per-user SSE stream filtering)
 *   - kow/apps/app/src/events/refresh.ts (StreamRefresher + QueryClient caches)
 *
 * Set Fixed = TRUE for the patched code, Fixed = FALSE to reproduce the
 * unpatched counterexamples (title_acquisition catalog-id probe leak and stale
 * SSE/React Query library/search caches after grant revocation).
 *)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    Users,      \* e.g. {"family", "bob"}
    Libraries,  \* e.g. {"films", "shows"}
    Fixed       \* TRUE for patched code, FALSE for pre-fix baseline

VARIABLES
    dbGrants,       \* [Users -> SUBSET Libraries] authoritative access_grants
    modalOpen,      \* BOOLEAN: Admin has UserModal open for "family"
    modalSelection, \* SUBSET Libraries: toggles in UserModal Library access tab
    feedSeen,       \* [Users -> SUBSET Libraries]: Feed::sees snapshot
    feedQueue,      \* [Users -> Seq(SUBSET (Libraries \cup {"access"}))]
    clientCache,    \* [Users -> [libs: SUBSET Libraries, searchStale: BOOLEAN, titleStale: BOOLEAN]]
    leakObserved    \* BOOLEAN: unauthorized catalog response returned by server

vars == <<dbGrants, modalOpen, modalSelection, feedSeen, feedQueue, clientCache, leakObserved>>

MaxQueue == 2

AllBatches == SUBSET (Libraries \cup {"access"})

TypeOK ==
    /\ dbGrants \in [Users -> SUBSET Libraries]
    /\ modalOpen \in BOOLEAN
    /\ modalSelection \in SUBSET Libraries
    /\ feedSeen \in [Users -> SUBSET Libraries]
    /\ \A u \in Users : feedQueue[u] \in Seq(AllBatches) /\ Len(feedQueue[u]) <= MaxQueue
    /\ \A u \in Users :
        /\ clientCache[u].libs \subseteq Libraries
        /\ clientCache[u].searchStale \in BOOLEAN
        /\ clientCache[u].titleStale \in BOOLEAN
    /\ leakObserved \in BOOLEAN

Init ==
    /\ dbGrants = [u \in Users |-> {}]
    /\ modalOpen = FALSE
    /\ modalSelection = {}
    /\ feedSeen = [u \in Users |-> {}]
    /\ feedQueue = [u \in Users |-> <<>>]
    /\ clientCache = [u \in Users |-> [libs |-> {}, searchStale |-> FALSE, titleStale |-> FALSE]]
    /\ leakObserved = FALSE

\* UserModal.tsx: open modal for "family" with current user.library_ids.
OpenUserModal ==
    /\ ~modalOpen
    /\ modalOpen' = TRUE
    /\ modalSelection' = dbGrants["family"]
    /\ UNCHANGED <<dbGrants, feedSeen, feedQueue, clientCache, leakObserved>>

\* UserModal.tsx: toggle one library switch in the Library access tab.
ToggleModalLibrary(lib) ==
    /\ modalOpen
    /\ modalSelection' = IF lib \in modalSelection
                            THEN modalSelection \ {lib}
                            ELSE modalSelection \cup {lib}
    /\ UNCHANGED <<dbGrants, modalOpen, feedSeen, feedQueue, clientCache, leakObserved>>

\* UserModal.tsx Save -> PUT /api/v1/admin/users/family/libraries ->
\* access::Store::set_user_libraries -> announces Change::access() + Change::library(id).
SaveUserModal ==
    /\ modalOpen
    /\ \A u \in Users : Len(feedQueue[u]) < MaxQueue
    /\ LET old == dbGrants["family"]
           affected == (old \ modalSelection) \cup (modalSelection \ old)
           batch == {"access"} \cup affected
       IN
        /\ dbGrants' = [dbGrants EXCEPT !["family"] = modalSelection]
        /\ modalOpen' = FALSE
        /\ modalSelection' = {}
        /\ clientCache' = [u \in Users |->
            IF u = "family" /\ affected # {}
                THEN [clientCache[u] EXCEPT !.searchStale = TRUE, !.titleStale = TRUE]
                ELSE clientCache[u]]
        /\ feedQueue' = [u \in Users |-> Append(feedQueue[u], batch)]
    /\ UNCHANGED <<feedSeen, leakObserved>>

\* PUT /api/v1/admin/libraries/{id}/access toggling user u on library lib.
AdminDirectToggleAccess(u, lib) ==
    /\ ~modalOpen
    /\ \A x \in Users : Len(feedQueue[x]) < MaxQueue
    /\ LET old == dbGrants[u]
           newSet == IF lib \in old THEN old \ {lib} ELSE old \cup {lib}
           batch == {"access", lib}
       IN
        /\ dbGrants' = [dbGrants EXCEPT ![u] = newSet]
        /\ clientCache' = [x \in Users |->
            IF x = u /\ newSet # old
                THEN [clientCache[x] EXCEPT !.searchStale = TRUE, !.titleStale = TRUE]
                ELSE clientCache[x]]
        /\ feedQueue' = [x \in Users |-> Append(feedQueue[x], batch)]
    /\ UNCHANGED <<modalOpen, modalSelection, feedSeen, leakObserved>>

\* Helper: union of all library ids across queued batches for user u.
QueuedLibs(q) ==
    UNION { q[i] \cap Libraries : i \in 1..Len(q) }

\* src/server/events.rs Feed::next + kow/apps/app/src/events/refresh.ts StreamRefresher.
FeedDeliver(u) ==
    /\ Len(feedQueue[u]) > 0
    /\ LET q == feedQueue[u]
           prev == feedSeen[u]
           next == dbGrants[u]
           batchLibs == QueuedLibs(q)
           multiAccess == Len(q) > 1
           delivered ==
               IF Fixed
                   THEN {lib \in batchLibs : multiAccess \/ lib \in next \/ lib \in prev}
                   ELSE {lib \in batchLibs : lib \in next}
       IN
        /\ feedSeen' = [feedSeen EXCEPT ![u] = next]
        /\ feedQueue' = [feedQueue EXCEPT ![u] = <<>>]
        /\ clientCache' = [clientCache EXCEPT ![u] =
            IF delivered = {}
                THEN @
                ELSE IF Fixed
                    THEN [libs |-> dbGrants[u], searchStale |-> FALSE, titleStale |-> FALSE]
                    ELSE [@ EXCEPT !.titleStale = FALSE]]
    /\ UNCHANGED <<dbGrants, modalOpen, modalSelection, leakObserved>>

\* User opens Home/Libraries/Search in kow and fetches live /api/v1/libraries + /api/v1/search.
UserReadsLivePages(u) ==
    /\ clientCache' = [clientCache EXCEPT ![u] =
        [libs |-> dbGrants[u], searchStale |-> FALSE, titleStale |-> FALSE]]
    /\ UNCHANGED <<dbGrants, modalOpen, modalSelection, feedSeen, feedQueue, leakObserved>>

\* User probes GET /api/v1/titles/{catalog_item_in_lib}/acquisition.
\* Fixed: resolve_title checks identity::can_see and returns 404 when ungranted.
\* Buggy: resolve_title omitted can_see and leaked 200 on ungranted catalog ids.
UserQueriesTitleAcquisition(u, lib) ==
    /\ IF ~Fixed /\ ~(lib \in dbGrants[u])
           THEN leakObserved' = TRUE
           ELSE leakObserved' = leakObserved
    /\ UNCHANGED <<dbGrants, modalOpen, modalSelection, feedSeen, feedQueue, clientCache>>

\* All other routes (libraries, titles, rows, collections, movies, series, episodes,
\* seasons, languages, images, search, continue-watching, progress, playback, segments,
\* warm, download, Watch Together rooms) check visible / can_see against dbGrants.
UserQueriesGuardedRoute(u, lib) ==
    /\ UNCHANGED vars

Next ==
    \/ OpenUserModal
    \/ \E lib \in Libraries : ToggleModalLibrary(lib)
    \/ SaveUserModal
    \/ \E u \in Users, lib \in Libraries : AdminDirectToggleAccess(u, lib)
    \/ \E u \in Users : FeedDeliver(u)
    \/ \E u \in Users : UserReadsLivePages(u)
    \/ \E u \in Users, lib \in Libraries : UserQueriesTitleAcquisition(u, lib)
    \/ \E u \in Users, lib \in Libraries : UserQueriesGuardedRoute(u, lib)

Spec == Init /\ [][Next]_vars

\* ---- Invariants ------------------------------------------------------------

NoUnauthorizedServerLeak == ~leakObserved

\* Once queued SSE batches are delivered, no user's client cache holds a library
\* whose access was revoked, or stale search/title state for changed permissions.
NoStaleAccessAtRest ==
    \A u \in Users :
        Len(feedQueue[u]) = 0 =>
            /\ clientCache[u].libs \subseteq dbGrants[u]
            /\ clientCache[u].libs = dbGrants[u]
            /\ ~clientCache[u].searchStale
            /\ ~clientCache[u].titleStale

=============================================================================
