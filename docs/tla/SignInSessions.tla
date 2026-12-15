--------------------------- MODULE SignInSessions ---------------------------
(* Sign-in sessions of one user against the three operations that end them.
 *
 * Code this module describes (one action here is one database statement or
 * one section under the cache mutex there):
 *   - crates/accounts/src/users/mod.rs
 *       Service::lookup_session      Start, ReadSession, ReadUser, Insert
 *       SessionCache                 cache, gen (the eviction count)
 *       Service::revoke_session      EndWrite/EndEvict of kind "revoke"
 *       Service::update (disable)    EndWrite/EndRevoke/EndEvict of kind "disable"
 *       Service::change_password     EndWrite/EndRevoke/EndEvict of kind "password"
 *       Service::verify_password     Verify
 *       Service::create_session_for, Store::create_session_checked   Issue
 *   - crates/accounts/src/auth/mod.rs
 *       Service::login_from          Verify then Issue
 *
 * The cast: "s" is a session the attacker holds (a stolen cookie, or their
 * own session on an account that is being taken back). The owner or an
 * administrator runs one ending operation, of a kind chosen at the start.
 * The attacker also knows the old password and signs in with it once.
 *
 * Both constants TRUE is the code as it is. Each one FALSE is the code
 * before a fix of 2026-12-14, kept so each property is seen to fail:
 *   - FixedCache = FALSE: lookup_session put what it had read into the
 *     cache even when the session was evicted after the read
 *     (NoAuthAfterEnd fails; SignInSessionsOldCache.cfg);
 *   - FixedIssue = FALSE: a sign-in opened its session without checking
 *     that the password it had verified was still the password
 *     (NoSessionFromOldProof fails; SignInSessionsOldIssue.cfg).
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    FixedCache, \* TRUE: the cache insert checks the eviction count
    FixedIssue, \* TRUE: the session insert checks the proof again
    Lookups,    \* requests that authenticate with session "s"
    MaxGen      \* bound on the eviction count, for TypeOK only

VARIABLES
    kind,        \* which ending operation runs: "revoke", "disable", "password"
    dbRevoked,   \* auth_sessions.revoked_at of "s" is set
    dbDisabled,  \* users.disabled
    dbNewPw,     \* credentials.password_hash is the new password's
    born,        \* the session the attacker's sign-in opens: "none", "open", "revoked"
    cache,       \* "s" is in the session cache
    gen,         \* SessionCache eviction count
    lk,          \* per lookup: pc, the eviction count seen, whether it began after the end
    endPc,       \* the ending operation: "write", "revoke", "evict", "done"
    signPc,      \* the attacker's sign-in: "idle", "verified", "done", "refused"
    staleAuth    \* a lookup that began after the end finished was let in

vars == <<kind, dbRevoked, dbDisabled, dbNewPw, born, cache, gen, lk, endPc, signPc, staleAuth>>

Kinds == {"revoke", "disable", "password"}
LookupPc == {"idle", "readSession", "readUser", "insert"}

TypeOK ==
    /\ kind \in Kinds
    /\ dbRevoked \in BOOLEAN
    /\ dbDisabled \in BOOLEAN
    /\ dbNewPw \in BOOLEAN
    /\ born \in {"none", "open", "revoked"}
    /\ cache \in BOOLEAN
    /\ gen \in 0..MaxGen
    /\ lk \in [Lookups -> [pc : LookupPc, seen : 0..MaxGen, late : BOOLEAN]]
    /\ endPc \in {"write", "revoke", "evict", "done"}
    /\ signPc \in {"idle", "verified", "done", "refused"}
    /\ staleAuth \in BOOLEAN

Init ==
    /\ kind \in Kinds
    /\ dbRevoked = FALSE
    /\ dbDisabled = FALSE
    /\ dbNewPw = FALSE
    /\ born = "none"
    /\ cache = FALSE
    /\ gen = 0
    /\ lk = [r \in Lookups |-> [pc |-> "idle", seen |-> 0, late |-> FALSE]]
    /\ endPc = "write"
    /\ signPc = "idle"
    /\ staleAuth = FALSE

EndDone == endPc = "done"

\* SessionCache::evict_*: drops the entry and counts the eviction.
Evicted == /\ cache' = FALSE
           /\ gen' = IF gen < MaxGen THEN gen + 1 ELSE gen

----------------------------------------------------------------------------
\* lookup_session

\* The first section under the cache mutex. A hit answers at once. A miss
\* notes the eviction count (SessionCache::get, the Miss it returns).
Start(r) ==
    /\ lk[r].pc = "idle"
    /\ IF cache
         THEN /\ staleAuth' = (staleAuth \/ EndDone)
              /\ UNCHANGED lk
         ELSE /\ lk' = [lk EXCEPT ![r] = [pc |-> "readSession", seen |-> gen, late |-> EndDone]]
              /\ UNCHANGED staleAuth
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, born, cache, gen, endPc, signPc>>

\* Store::session_by_token_hash. A revoked row refuses.
ReadSession(r) ==
    /\ lk[r].pc = "readSession"
    /\ lk' = [lk EXCEPT ![r].pc = IF dbRevoked THEN "idle" ELSE "readUser"]
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, born, cache, gen, endPc, signPc, staleAuth>>

\* Store::user_by_id. A disabled user refuses.
ReadUser(r) ==
    /\ lk[r].pc = "readUser"
    /\ lk' = [lk EXCEPT ![r].pc = IF dbDisabled THEN "idle" ELSE "insert"]
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, born, cache, gen, endPc, signPc, staleAuth>>

\* SessionCache::insert, then the request is let in. The fixed code keeps
\* the entry only when nothing was evicted since Start.
Insert(r) ==
    /\ lk[r].pc = "insert"
    /\ cache' = IF FixedCache /\ gen # lk[r].seen THEN cache ELSE TRUE
    /\ staleAuth' = (staleAuth \/ lk[r].late)
    /\ lk' = [lk EXCEPT ![r].pc = "idle"]
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, born, gen, endPc, signPc>>

\* An entry older than SESSION_CACHE_TTL_MS is not used: it may go at any time.
CacheExpires ==
    /\ cache
    /\ cache' = FALSE
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, born, gen, lk, endPc, signPc, staleAuth>>

----------------------------------------------------------------------------
\* The ending operation.

\* Its first statement: revoke_session marks the row; update sets
\* users.disabled; change_password stores the new hash.
EndWrite ==
    /\ endPc = "write"
    /\ dbRevoked' = IF kind = "revoke" THEN TRUE ELSE dbRevoked
    /\ dbDisabled' = IF kind = "disable" THEN TRUE ELSE dbDisabled
    /\ dbNewPw' = IF kind = "password" THEN TRUE ELSE dbNewPw
    /\ endPc' = IF kind = "revoke" THEN "evict" ELSE "revoke"
    /\ UNCHANGED <<kind, born, cache, gen, lk, signPc, staleAuth>>

\* revoke_user_sessions / revoke_other_sessions: every open session of the
\* user that is not the one the owner keeps.
EndRevoke ==
    /\ endPc = "revoke"
    /\ dbRevoked' = TRUE
    /\ born' = IF born = "open" THEN "revoked" ELSE born
    /\ endPc' = "evict"
    /\ UNCHANGED <<kind, dbDisabled, dbNewPw, cache, gen, lk, signPc, staleAuth>>

\* evict_session / evict_user, after which the operation returns.
EndEvict ==
    /\ endPc = "evict"
    /\ Evicted
    /\ endPc' = "done"
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, born, lk, signPc, staleAuth>>

----------------------------------------------------------------------------
\* The attacker signs in with the old password.

\* verify_password: reads the stored hash and the user; the old password
\* matches only the old hash, and a disabled user is refused.
Verify ==
    /\ signPc = "idle"
    /\ signPc' = IF dbNewPw \/ dbDisabled THEN "refused" ELSE "verified"
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, born, cache, gen, lk, endPc, staleAuth>>

\* create_session_for. The fixed code checks, in the transaction that
\* inserts the session, that the verified hash is still the stored one and
\* the user is still enabled.
Issue ==
    /\ signPc = "verified"
    /\ IF FixedIssue /\ (dbNewPw \/ dbDisabled)
         THEN /\ signPc' = "refused"
              /\ UNCHANGED born
         ELSE /\ signPc' = "done"
              /\ born' = "open"
    /\ UNCHANGED <<kind, dbRevoked, dbDisabled, dbNewPw, cache, gen, lk, endPc, staleAuth>>

----------------------------------------------------------------------------

Next ==
    \/ \E r \in Lookups : Start(r) \/ ReadSession(r) \/ ReadUser(r) \/ Insert(r)
    \/ CacheExpires
    \/ EndWrite \/ EndRevoke \/ EndEvict
    \/ Verify \/ Issue

Spec == Init /\ [][Next]_vars

\* Once a sign-out, a revocation, a disable or a password change has
\* returned, no request that begins afterwards gets in with a session that
\* operation ended.
NoAuthAfterEnd == ~staleAuth

\* Once a password change or a disable has returned, no session is open that
\* was opened with the password as it was before.
NoSessionFromOldProof ==
    (EndDone /\ kind \in {"disable", "password"}) => born # "open"

=============================================================================
