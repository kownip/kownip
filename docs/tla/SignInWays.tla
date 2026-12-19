----------------------------- MODULE SignInWays -----------------------------
(* The ways in of the administrators against every change that can take one.
 *
 * Code this module describes:
 *   - crates/accounts/src/ways_in.rs
 *       Ways::hold                     Begin (the lock)
 *       Held::ways_in                  CanSignIn
 *       Held::check_settings           Check of a "settings" change
 *       Held::removal_allowed          Check of a "password" or "passkey" removal
 *       Held::an_admin_can_sign_in     AnAdminCan, also Check of "demote"
 *   - crates/admin/src/settings/service.rs, Service::patch
 *       (keep_a_way_in, then the store and the applier)   "settings"
 *   - crates/accounts/src/passkeys/mod.rs
 *       Service::{remove_password, delete}                "password", "passkey"
 *   - crates/accounts/src/users/mod.rs, Service::update   "demote"
 *
 * Every change runs in two steps, a check on the state after it and the write,
 * and other changes can run between the two unless they share the lock. One
 * passkey per administrator and host; a host stands for the public URL. Linked
 * outside accounts are left out: they behave as a password that is always on.
 * "Passkeys cannot work at this address" is left out too.
 *
 * Both constants TRUE is the code as it is. Each one FALSE is the code before
 * 2026-12-18, kept so the rule is seen to fail:
 *   - Locked = FALSE: settings, demotions and the removals of one user each
 *     had a lock of their own, so two kinds could interleave
 *     (SignInWaysOldLock.cfg);
 *   - CountsWorking = FALSE: the checks counted the stored password and
 *     passkeys, whether or not they could sign in (SignInWaysOldCount.cfg).
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Admins, Hosts,
    Locked,         \* TRUE: one lock from the check to the write
    CountsWorking   \* TRUE: the check counts only the ways that work

VARIABLES
    methods,    \* "both", "password" or "passkey"
    host,       \* the host of the public URL
    admin,      \* who is an enabled administrator
    password,   \* who has a password
    passkeys,   \* <<administrator, host>> per passkey
    pending     \* the checked changes that are not written yet

vars == <<methods, host, admin, password, passkeys, pending>>

Methods == {"both", "password", "passkey"}

Changes ==
    [kind : {"settings"}, by : Admins, methods : Methods, host : Hosts]
    \cup [kind : {"password", "demote"}, by : Admins]
    \cup [kind : {"passkey"}, by : Admins, host : Hosts]

TypeOK ==
    /\ methods \in Methods
    /\ host \in Hosts
    /\ admin \subseteq Admins
    /\ password \subseteq Admins
    /\ passkeys \subseteq (Admins \X Hosts)
    /\ pending \subseteq Changes

\* Whether a can sign in when the settings are m and h and the stored
\* passwords and passkeys are pw and pk.
CanSignIn(a, m, h, pw, pk) ==
    \/ m # "passkey" /\ a \in pw
    \/ m # "password" /\ <<a, h>> \in pk

AnAdminCan(m, h, ad, pw, pk) == \E a \in ad : CanSignIn(a, m, h, pw, pk)

\* What a check believes: the truth, or what is stored.
Believed(a, m, h, pw, pk) ==
    IF CountsWorking
      THEN CanSignIn(a, m, h, pw, pk)
      ELSE a \in pw \/ \E k \in Hosts : <<a, k>> \in pk

\* The state after a change.
M(c) == IF c.kind = "settings" THEN c.methods ELSE methods
H(c) == IF c.kind = "settings" THEN c.host ELSE host
Ad(c) == IF c.kind = "demote" THEN admin \ {c.by} ELSE admin
Pw(c) == IF c.kind = "password" THEN password \ {c.by} ELSE password
Pk(c) == IF c.kind = "passkey" THEN passkeys \ {<<c.by, c.host>>} ELSE passkeys

Allowed(c) ==
    LET believed(a) == Believed(a, M(c), H(c), Pw(c), Pk(c))
    IN CASE c.kind = "demote" -> \E a \in Ad(c) : believed(a)
         [] c.kind = "settings" -> believed(c.by) /\ \E a \in Ad(c) : believed(a)
         [] OTHER -> believed(c.by)

Init ==
    /\ methods = "both"
    /\ host \in Hosts
    /\ admin = Admins
    /\ password = Admins
    /\ passkeys \in SUBSET (Admins \X {host})
    /\ pending = {}

Removals == {"password", "passkey"}

\* The locks of before: one per kind, and one user's row for the removals.
OldLock(c, p) ==
    \/ c.kind = p.kind /\ c.kind \notin Removals
    \/ {c.kind, p.kind} \subseteq Removals /\ c.by = p.by

Begin(c) ==
    /\ IF Locked THEN pending = {} ELSE \A p \in pending : ~OldLock(c, p)
    /\ c.by \in admin
    /\ c \notin pending
    /\ Cardinality(pending) < 2
    /\ Allowed(c)
    /\ pending' = pending \cup {c}
    /\ UNCHANGED <<methods, host, admin, password, passkeys>>

Write(c) ==
    /\ c \in pending
    /\ pending' = pending \ {c}
    /\ methods' = M(c)
    /\ host' = H(c)
    /\ admin' = Ad(c)
    /\ password' = Pw(c)
    /\ passkeys' = Pk(c)

\* Adding a way in is never checked and takes no lock: a passkey belongs to the
\* host in use.
Add(a) ==
    /\ password' \in {password, password \cup {a}}
    /\ passkeys' \in {passkeys, passkeys \cup {<<a, host>>}}
    /\ UNCHANGED <<methods, host, admin, pending>>

Next ==
    \/ \E c \in Changes : Begin(c) \/ Write(c)
    \/ \E a \in Admins : Add(a)

Spec == Init /\ [][Next]_vars

\* There is always an enabled administrator who can sign in.
SomeAdminCanSignIn == AnAdminCan(methods, host, admin, password, passkeys)

=============================================================================
