//! Room state machine tests.

use super::*;

const T0: i64 = 1_793_275_200_000;
const DURATION: i64 = 600_000;

struct Sim {
    room: Room,
    now: Timestamp,
}

impl Sim {
    fn with(settings: Settings, start_ms: i64) -> Sim {
        let now = Timestamp(T0);
        let room = Room::new(
            now,
            RoomInit {
                id: "r1".into(),
                code: "ABC".into(),
                host: "u-host".into(),
                item_id: Some("item".into()),
                file_id: Some("file".into()),
                duration_ms: DURATION,
                start_ms,
                settings,
            },
        );
        Sim { room, now }
    }

    fn new() -> Sim {
        Sim::with(Settings::default(), 0)
    }

    fn advance(&mut self, ms: i64) {
        self.now = Timestamp(self.now.0 + ms);
    }

    fn event(&mut self, event: Event) -> Vec<Out> {
        self.room.handle(self.now, event)
    }

    fn cmd(&mut self, member: &str, command: Command) -> Vec<Out> {
        self.event(Event::Command {
            member: member.into(),
            command,
        })
    }

    /// Joins and starts watching, as a device that shows the player does.
    fn join(&mut self, member: &str) -> Vec<Out> {
        let mut outs = self.join_only(member);
        outs.extend(self.cmd(member, Command::Here));
        outs
    }

    /// Joins without watching: a device connected only for the widget.
    fn join_only(&mut self, member: &str) -> Vec<Out> {
        // The host member is "a"; everyone else is a plain user.
        let user_id = if member == "a" { "u-host" } else { member };
        self.event(Event::Join {
            member: member.into(),
            user_id: user_id.into(),
            name: member.into(),
            caps: Caps { rate: true },
            own_access: true,
            via_code: false,
        })
    }

    fn rev(&self) -> u64 {
        self.room.snapshot().rev
    }

    fn pos(&self) -> i64 {
        self.room.snapshot().position_ms
    }

    fn ready(&mut self, member: &str) -> Vec<Out> {
        let (rev, position_ms) = (self.rev(), self.pos());
        self.cmd(member, Command::Ready { rev, position_ms })
    }

    fn play(&mut self, member: &str) -> Vec<Out> {
        let seen_rev = self.rev();
        self.cmd(member, Command::Play { seen_rev })
    }

    fn pause(&mut self, member: &str) -> Vec<Out> {
        let seen_rev = self.rev();
        self.cmd(
            member,
            Command::Pause {
                seen_rev,
                position_ms: None,
            },
        )
    }

    fn seek(&mut self, member: &str, position_ms: i64) -> Vec<Out> {
        self.cmd(member, Command::Seek { position_ms })
    }

    fn snap(&self) -> Snapshot {
        self.room.snapshot()
    }

    /// Members join and settle: the room ends Paused.
    fn paused_with(members: &[&str]) -> Sim {
        let mut sim = Sim::new();
        for m in members {
            sim.join(m);
        }
        for m in members {
            sim.ready(m);
        }
        assert_eq!(sim.snap().phase, Phase::Paused);
        sim
    }

    /// Members join, settle and play; the lead has elapsed.
    fn playing_with(members: &[&str]) -> Sim {
        let mut sim = Sim::paused_with(members);
        sim.play(members[0]);
        assert_eq!(sim.snap().phase, Phase::Playing);
        sim.advance(2_000);
        sim
    }
}

fn last_snapshot(outs: &[Out]) -> Option<Snapshot> {
    outs.iter().rev().find_map(|o| match o {
        Out::State(s) => Some((**s).clone()),
        _ => None,
    })
}

fn states(outs: &[Out]) -> usize {
    outs.iter().filter(|o| matches!(o, Out::State(_))).count()
}

fn members_outs(outs: &[Out]) -> usize {
    outs.iter().filter(|o| matches!(o, Out::Members(_))).count()
}

// ---- stalls ----

impl Sim {
    fn buffering(&mut self, member: &str) -> Vec<Out> {
        let position_ms = self.room.position_at(self.now);
        self.cmd(member, Command::Buffering { position_ms })
    }

    fn buffered(&mut self, member: &str) -> Vec<Out> {
        let position_ms = self.room.position_at(self.now);
        self.cmd(member, Command::Buffered { position_ms })
    }

    /// `member` stalls and stays stalled past the grace; returns the tick's outs.
    fn long_stall(&mut self, member: &str) -> Vec<Out> {
        self.buffering(member);
        self.advance(STALL_GRACE);
        self.event(Event::Tick)
    }

    /// Everyone reports ready for the open gate and the lead elapses.
    fn resume(&mut self, members: &[&str]) {
        for m in members {
            self.ready(m);
        }
        assert_eq!(self.snap().phase, Phase::Playing);
        self.advance(2_000);
    }
}

fn is_waiting_resume(sim: &Sim) -> bool {
    matches!(sim.snap().phase, Phase::Waiting { resume: true, .. })
}

// ---- hosts ----

impl Sim {
    fn join_as(&mut self, member: &str, user: &str, own_access: bool) -> Vec<Out> {
        self.event(Event::Join {
            member: member.into(),
            user_id: user.into(),
            name: member.into(),
            caps: Caps { rate: true },
            own_access,
            via_code: false,
        })
    }

    fn drop_member(&mut self, member: &str) {
        self.event(Event::Disconnect {
            member: member.into(),
        });
    }

    fn acting(&self) -> Option<String> {
        self.snap().acting_host
    }
}

/// Host "a" (user u-host), then b, c, each joined 10 ms apart, all ready.
fn host_room(control: Control) -> Sim {
    let mut sim = Sim::with(
        Settings {
            control,
            ..Settings::default()
        },
        0,
    );
    for m in ["a", "b", "c"] {
        sim.join(m);
        sim.advance(10);
    }
    for m in ["a", "b", "c"] {
        sim.ready(m);
    }
    assert_eq!(sim.snap().phase, Phase::Paused);
    sim
}

#[test]
fn a_second_host_device_keeps_the_host_present() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(10);
    sim.join_as("a2", "u-host", true);
    sim.advance(10);
    sim.join("b");
    for m in ["a", "a2", "b"] {
        sim.ready(m);
    }
    sim.drop_member("a");
    sim.advance(60_000);
    assert!(sim.event(Event::Tick).is_empty());
    assert_eq!(sim.acting(), None);
    sim.drop_member("a2");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
}

#[test]
fn a_new_device_drops_the_users_away_devices_and_keeps_their_place() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(10);
    sim.join_as("s1", "sam", true);
    let s1_joined = sim.room.member("s1").unwrap().joined_at;
    sim.advance(10);
    sim.join_as("s2", "sam", true);
    sim.drop_member("s1");
    sim.advance(60_000);
    // s2 is still connected: s1 stays as the user's other device until a
    // new device joins.
    sim.drop_member("s2");
    sim.join_as("s3", "sam", true);
    assert!(sim.room.member("s1").is_none());
    assert!(sim.room.member("s2").is_none());
    assert_eq!(sim.room.member("s3").unwrap().joined_at, s1_joined);
    assert!(sim.room.member("a").is_some());
}

#[test]
fn a_connected_second_device_is_kept() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.join_as("s1", "sam", true);
    sim.join_as("s2", "sam", true);
    assert!(sim.room.member("s1").is_some());
    assert!(sim.room.member("s2").is_some());
}

#[test]
fn kick_follows_the_host_rules() {
    let mut sim = host_room(Control::Everyone);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    let kick = |m: &str| Command::Kick { member: m.into() };
    assert_eq!(
        sim.cmd("b", kick("a")),
        vec![Out::Error {
            member: "b".into(),
            code: "not_allowed"
        }]
    );
    assert!(matches!(
        sim.cmd("c", kick("b")).as_slice(),
        [Out::Error {
            code: "not_allowed",
            ..
        }]
    ));
    let outs = sim.cmd("b", kick("c"));
    assert_eq!(members_outs(&outs), 1);
    assert!(sim.room.member("c").is_none());

    // The host kicks the acting host: both the member and the role go.
    sim.join("a");
    assert_eq!(sim.acting(), None);
    let outs = sim.cmd("a", kick("b"));
    assert_eq!(members_outs(&outs), 1);
    assert!(sim.room.member("b").is_none());
}

// ---- late joiners ----

fn has_error(outs: &[Out], code: &str) -> bool {
    outs.iter()
        .any(|o| matches!(o, Out::Error { code: c, .. } if *c == code))
}

impl Sim {
    fn in_sync(&mut self, member: &str, offset: i64) -> Vec<Out> {
        let at = self.now;
        let position_ms = self.room.position_at(at) + offset;
        self.cmd(member, Command::InSync { position_ms, at })
    }

    fn gate_of(&self, member: &str) -> Gate {
        self.room.member(member).unwrap().gate
    }
}

#[test]
fn resume_now_ends_the_gate_and_laggards_become_joining() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    sim.cmd("a", Command::WaitFor { member: "c".into() });
    sim.ready("a");
    sim.cmd("a", Command::ResumeNow);
    assert_eq!(sim.snap().phase, Phase::Playing);
    assert_eq!(sim.gate_of("b"), Gate::Joining);
    assert_eq!(sim.gate_of("c"), Gate::Joining);
    assert_eq!(sim.gate_of("a"), Gate::Normal);
}

// ---- item end and up next ----

fn next_item(no_access: &[&str], host_has_access: bool) -> NextItem {
    NextItem {
        item_id: "item2".into(),
        file_id: "file2".into(),
        duration_ms: 300_000,
        no_access: no_access.iter().map(|u| u.to_string()).collect(),
        host_has_access,
    }
}

fn has_out(outs: &[Out], f: impl Fn(&Out) -> bool) -> bool {
    outs.iter().any(f)
}

impl Sim {
    /// Members play to the end of the item; the room is Ended.
    fn ended_with(members: &[&str]) -> Sim {
        let mut sim = Sim::playing_with(members);
        sim.advance(DURATION);
        let outs = sim.event(Event::Tick);
        assert!(has_out(&outs, |o| matches!(o, Out::NeedNext)));
        assert_eq!(sim.snap().phase, Phase::Ended);
        sim
    }

    fn candidate(&mut self, item: NextItem) -> Vec<Out> {
        self.event(Event::NextCandidate(Some(item)))
    }
}

// ---- settings, invites and access ----

fn patch() -> SettingsPatch {
    SettingsPatch::default()
}

impl Sim {
    fn set(&mut self, member: &str, p: SettingsPatch) -> Vec<Out> {
        self.cmd(member, Command::SetSettings(p))
    }

    fn access(&mut self, access: Access) {
        self.set(
            "a",
            SettingsPatch {
                access: Some(access),
                ..patch()
            },
        );
    }

    fn decision(&self, user: &str) -> JoinDecision {
        self.room.join_decision(user, true, false)
    }
}

#[test]
fn join_decision_covers_every_answer() {
    let mut sim = host_room(Control::Everyone);
    assert_eq!(sim.decision("x"), JoinDecision::Allow);
    assert_eq!(
        sim.room.join_decision("x", false, false),
        JoinDecision::NeedShare
    );

    sim.access(Access::Closed);
    assert_eq!(sim.decision("x"), JoinDecision::NeedCode);
    assert_eq!(sim.room.join_decision("x", true, true), JoinDecision::Allow);
    assert_eq!(sim.decision("b"), JoinDecision::Allow); // a member
    sim.cmd(
        "a",
        Command::Invite {
            user_ids: vec!["x".into()],
        },
    );
    assert_eq!(sim.decision("x"), JoinDecision::Allow);
    sim.cmd(
        "a",
        Command::Uninvite {
            user_id: "x".into(),
        },
    );
    assert_eq!(sim.decision("x"), JoinDecision::NeedCode);
    let outs = sim.cmd(
        "b",
        Command::Invite {
            user_ids: vec!["x".into()],
        },
    );
    assert!(has_error(&outs, "not_allowed"));

    sim.set(
        "a",
        SettingsPatch {
            max_members: Some(3),
            ..patch()
        },
    );
    assert_eq!(sim.decision("x"), JoinDecision::Full);
    assert_eq!(sim.decision("b"), JoinDecision::Allow);

    sim.event(Event::FileGone);
    assert_eq!(sim.decision("b"), JoinDecision::Refuse);
}

#[test]
fn a_cant_play_member_is_cleared_by_in_sync() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    sim.cmd(
        "c",
        Command::CantPlay {
            reason: "codec".into(),
        },
    );
    sim.in_sync("c", 0);
    assert_eq!(sim.room.member("c").unwrap().cant_play, None);
    assert_eq!(sim.gate_of("c"), Gate::Normal);
}

#[test]
fn switching_items_clears_cant_play() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.cmd(
        "b",
        Command::CantPlay {
            reason: "codec".into(),
        },
    );
    assert!(sim.room.member("b").unwrap().cant_play.is_some());
    sim.candidate(next_item(&[], true));
    sim.cmd("a", Command::NextNow);
    assert_eq!(sim.snap().item_id.as_deref(), Some("item2"));
    assert!(sim.room.member("b").unwrap().cant_play.is_none());
}

// ---- save and restore ----

#[test]
fn the_snapshot_names_who_changed_playback() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    // The settle that ended the first wait was the gate's doing.
    assert_eq!(sim.snap().changed_by, None);

    // A play by "b" is theirs, even though the gate then passes on its own
    // (that later change clears the author).
    sim.cmd(
        "b",
        Command::Play {
            seen_rev: sim.rev(),
        },
    );
    assert_eq!(sim.snap().changed_by.as_deref(), Some("b"));
    sim.advance(2_000);
    sim.event(Event::Tick);

    sim.seek("a", 4_000);
    assert_eq!(sim.snap().changed_by.as_deref(), Some("a"));
    // The seek opens a gate; both members settle and the gate passes.
    sim.ready("a");
    let outs = sim.ready("b");
    let after = last_snapshot(&outs).expect("a state");
    assert_eq!(after.changed_by, None, "a gate pass is automatic");

    sim.pause("b");
    assert_eq!(sim.snap().changed_by.as_deref(), Some("b"));
    // A rejected command does not claim authorship.
    let rev = sim.rev();
    sim.cmd("b", Command::Play { seen_rev: rev - 1 });
    assert_eq!(sim.snap().changed_by.as_deref(), Some("b"));
}

// ---- audit additions (plan section 8.1) ----

#[test]
fn each_stall_policy_against_the_same_stall_script() {
    // Member b stalls past the grace three times, the room resumes between.
    let run = |policy: StallPolicy| {
        let mut sim = Sim::with(
            Settings {
                stall_policy: policy,
                ..Settings::default()
            },
            0,
        );
        for m in ["a", "b"] {
            sim.join(m);
        }
        sim.ready("a");
        sim.ready("b");
        sim.play("a");
        sim.advance(2_000);
        let mut pauses = 0;
        for _ in 0..3 {
            sim.long_stall("b");
            if is_waiting_resume(&sim) {
                pauses += 1;
                sim.resume(&["a", "b"]);
            } else {
                sim.buffered("b");
                sim.advance(100);
            }
        }
        (pauses, sim.gate_of("b"))
    };
    assert_eq!(run(StallPolicy::PauseOnce), (2, Gate::CatchUp));
    assert_eq!(run(StallPolicy::Never), (0, Gate::Normal));
    assert_eq!(run(StallPolicy::Always), (3, Gate::Normal));
}

#[test]
fn up_next_runs_under_the_acting_host() {
    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    sim.advance(DURATION);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().phase, Phase::Ended);

    // The acting host can access the next item: the countdown runs.
    sim.candidate(next_item(&[], true));
    assert!(sim.snap().up_next.unwrap().at.is_some());
    // Members without access are put to the acting host.
    sim.cmd("b", Command::CancelNext);
    assert_eq!(sim.snap().up_next, None);
    let outs = sim.candidate(next_item(&["c"], true));
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::SharePrompt { kind: "next", .. }
    )));
    let outs = sim.cmd(
        "b",
        Command::NextDecision {
            choice: NextChoice::Without,
        },
    );
    assert!(!has_error(&outs, "not_allowed"));
    sim.cmd("b", Command::NextNow);
    assert_eq!(sim.snap().item_id.as_deref(), Some("item2"));
}

#[test]
fn a_deleted_host_account_passes_the_role_on_as_leave_does() {
    let mut sim = host_room(Control::Host);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    let outs = sim.event(Event::UserDeleted {
        user_id: "u-host".into(),
    });
    assert_eq!(states(&outs), 1);
    let s = sim.snap();
    assert_eq!(s.host, "b");
    assert_eq!(s.acting_host, None);
    assert!(sim.room.member("a").is_none());

    // No acting host: the member who joined first.
    let mut sim = host_room(Control::Host);
    sim.event(Event::UserDeleted {
        user_id: "u-host".into(),
    });
    assert_eq!(sim.snap().host, "b");

    // A deleted member who is not the host just goes.
    sim.event(Event::UserDeleted {
        user_id: "c".into(),
    });
    assert!(sim.room.member("c").is_none());
    assert_eq!(sim.snap().host, "b");

    // Nobody left to take over: the room ends.
    let outs = sim.event(Event::UserDeleted {
        user_id: "b".into(),
    });
    assert!(outs.contains(&Out::Ended { reason: "no_host" }));
}

// ---- rooms without a title and set_item (L13) ----

impl Sim {
    /// A room with no title; the members have joined.
    fn idle_with(members: &[&str]) -> Sim {
        let mut sim = Sim::new();
        sim.room = Room::new(
            sim.now,
            RoomInit {
                id: "r1".into(),
                code: "ABC".into(),
                host: "u-host".into(),
                item_id: None,
                file_id: None,
                duration_ms: 0,
                start_ms: 0,
                settings: Settings::default(),
            },
        );
        for m in members {
            sim.join(m);
        }
        sim
    }

    fn set_item(&mut self, member: &str, item: NextItem) -> Vec<Out> {
        self.event(Event::SetItem {
            member: member.into(),
            item,
        })
    }
}

#[test]
fn a_room_with_no_title_is_listed_by_its_access_mode_alone() {
    let mut sim = Sim::idle_with(&["a", "b"]);
    // Without own access, and without a title: still listed.
    let open = sim.room.list_entry("stranger", false).expect("open");
    assert_eq!(open.join, ListJoin::Open);
    assert!(!open.show_title);
    sim.set(
        "a",
        SettingsPatch {
            access: Some(Access::Closed),
            ..patch()
        },
    );
    assert_eq!(
        sim.room.list_entry("stranger", false).unwrap().join,
        ListJoin::Locked
    );
    assert_eq!(
        sim.room.list_entry("b", false).unwrap().join,
        ListJoin::Invited
    );
    sim.set(
        "a",
        SettingsPatch {
            access: Some(Access::Hidden),
            ..patch()
        },
    );
    assert_eq!(sim.room.list_entry("stranger", false), None);
    assert!(sim.room.list_entry("b", false).is_some());
}

#[test]
fn members_of_an_idle_room_are_normal_and_all_wait_in_the_first_gate() {
    let mut sim = Sim::idle_with(&["a", "b"]);
    assert!(sim
        .room
        .member_views()
        .iter()
        .all(|m| m.gate == Gate::Normal));
    sim.set_item("a", next_item(&[], true));
    assert_eq!(
        sim.snap().waiting_on,
        vec!["a".to_string(), "b".to_string()]
    );
    sim.ready("a");
    assert_eq!(sim.snap().waiting_on, vec!["b".to_string()]);
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Paused);
    // With a title, a new joiner is Joining again.
    sim.join("c");
    assert_eq!(sim.room.member("c").unwrap().gate, Gate::Joining);
}

// ---- clear_item, here and away (2026-11-23) ----

#[test]
fn host_inheritance_clears_stale_title_prompts_and_never_kicks_new_host() {
    // Up-next prompt: u-host leaves, b (lacking item2) inherits host -> up_next is cleared.
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.candidate(next_item(&["b"], true));
    assert!(sim.snap().up_next.is_some());
    sim.cmd("a", Command::Leave);
    assert_eq!(sim.snap().host, "b");
    assert_eq!(sim.snap().up_next, None);
    let outs = sim.cmd(
        "b",
        Command::NextDecision {
            choice: NextChoice::Without,
        },
    );
    assert!(outs.is_empty());
    assert!(sim.room.member("b").is_some());

    // Pending set_item prompt: u-host leaves, b (lacking item2) inherits host -> pending_item cleared.
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.set_item("a", next_item(&["b"], true));
    assert_eq!(sim.room.pending_item_id(), Some("item2"));
    sim.cmd("a", Command::Leave);
    assert_eq!(sim.snap().host, "b");
    assert_eq!(sim.room.pending_item_id(), None);
    sim.cmd(
        "b",
        Command::NextDecision {
            choice: NextChoice::Without,
        },
    );
    assert_eq!(sim.snap().item_id.as_deref(), Some("item"));
}

#[test]
fn restored_pass_only_member_does_not_inherit_host() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.cmd(
        "a",
        Command::Share {
            user_ids: vec!["guest".into()],
        },
    );
    sim.join_as("g1", "guest", false);
    let saved = sim.room.save(sim.now);
    let (mut restored, _) = Room::restore(saved, sim.now);
    let outs = restored.handle(
        sim.now,
        Event::Command {
            member: "restored:u-host".into(),
            command: Command::Leave,
        },
    );
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Ended { reason: "no_host" }
    )));
}

#[test]
fn turning_auto_next_off_cancels_active_up_next() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.candidate(next_item(&[], true));
    assert!(sim.snap().up_next.is_some());
    sim.set(
        "a",
        SettingsPatch {
            auto_next: Some(false),
            ..patch()
        },
    );
    assert_eq!(sim.snap().up_next, None);
    sim.advance(UP_NEXT + 1_000);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().item_id.as_deref(), Some("item"));
    assert_eq!(sim.snap().phase, Phase::Ended);
}

#[test]
fn pending_item_and_up_next_do_not_collide_or_leak() {
    // set_item while up_next is open supersedes up_next.
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.candidate(next_item(&["b"], true));
    assert!(sim.snap().up_next.is_some());
    sim.set_item("a", next_item(&["b"], true));
    assert_eq!(sim.snap().up_next, None);
    assert_eq!(sim.room.pending_item_id(), Some("item2"));

    // end_item clears an unanswered pending_item.
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.set_item("a", next_item(&["b"], true));
    assert_eq!(sim.room.pending_item_id(), Some("item2"));
    sim.advance(DURATION);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert_eq!(sim.room.pending_item_id(), None);
}

#[test]
fn play_does_not_start_with_zero_playable_watchers() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    sim.cmd("a", Command::Away);
    sim.cmd("b", Command::Away);
    sim.play("a");
    assert_eq!(sim.snap().phase, Phase::Paused);

    // Same when the only watching member cannot play the file.
    sim.cmd("a", Command::Here);
    sim.cmd(
        "a",
        Command::CantPlay {
            reason: "codec".into(),
        },
    );
    sim.play("a");
    assert_eq!(sim.snap().phase, Phase::Paused);
}

#[test]
fn switching_or_setting_items_resets_catch_up_and_long_stalls() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    for _ in 0..3 {
        sim.long_stall("b");
        if is_waiting_resume(&sim) {
            sim.resume(&["a", "b"]);
        }
    }
    assert_eq!(sim.gate_of("b"), Gate::CatchUp);
    assert!(!sim.room.member("b").unwrap().long_stalls.is_empty());

    // Switching via up_next resets CatchUp and long_stalls.
    sim.advance(DURATION);
    sim.event(Event::Tick);
    sim.candidate(next_item(&[], true));
    sim.cmd("a", Command::NextNow);
    assert_eq!(sim.gate_of("b"), Gate::Normal);
    assert!(sim.room.member("b").unwrap().long_stalls.is_empty());

    // Direct set_item resets CatchUp too.
    sim.resume(&["a", "b"]);
    for _ in 0..3 {
        sim.long_stall("b");
        if is_waiting_resume(&sim) {
            sim.resume(&["a", "b"]);
        }
    }
    assert_eq!(sim.gate_of("b"), Gate::CatchUp);
    sim.set_item(
        "a",
        NextItem {
            item_id: "item3".into(),
            file_id: "file3".into(),
            duration_ms: 300_000,
            no_access: Vec::new(),
            host_has_access: true,
        },
    );
    assert_eq!(sim.gate_of("b"), Gate::Normal);
}

#[test]
fn acting_host_cannot_switch_to_title_that_real_host_lacks_access_to() {
    let mut sim = host_room(Control::Everyone);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    // Acting host b has access to item2, but real host u-host does not.
    let outs = sim.set_item("b", next_item(&["u-host"], true));
    assert!(has_error(&outs, "not_allowed"));
    assert_eq!(sim.room.pending_item_id(), None);
}

#[test]
fn acting_host_loses_role_when_new_title_leaves_it_without_own_access() {
    let mut sim = host_room(Control::Everyone);
    // Host opens a pending item that b lacks access to, then disconnects.
    sim.set_item("a", next_item(&["b"], true));
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    // b shares item2; after switching, b only has a pass so acting_host moves to c (who owns item2).
    sim.cmd(
        "b",
        Command::NextDecision {
            choice: NextChoice::Share,
        },
    );
    assert_eq!(sim.snap().item_id.as_deref(), Some("item2"));
    assert_eq!(sim.acting().as_deref(), Some("c"));
}

#[test]
fn solo_watcher_plays_with_zero_lead_and_reanchors_on_report() {
    let mut sim = Sim::paused_with(&["a"]);
    let t0 = sim.now;
    sim.play("a");
    assert_eq!(sim.snap().phase, Phase::Playing);
    // Solo watcher gets 0 ms lead (no future anchor that forces a local pause-and-restart).
    assert_eq!(sim.snap().anchor, t0);

    sim.advance(5_000);
    let rev_before = sim.rev();
    // Solo watcher reports actual position 600 ms behind server wall clock: room re-anchors cleanly without bumping rev.
    let outs = sim.cmd(
        "a",
        Command::Report {
            position_ms: 4_400,
            at: sim.now,
        },
    );
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.rev(), rev_before);
    assert_eq!(sim.pos(), 4_400);

    // Once a second watcher joins, lead_ms returns to >= MIN_LEAD and reports no longer re-anchor.
    sim.join("b");
    sim.cmd(
        "b",
        Command::InSync {
            position_ms: 4_400,
            at: sim.now,
        },
    );
    sim.advance(2_000);
    let outs2 = sim.cmd(
        "a",
        Command::Report {
            position_ms: 5_000,
            at: sim.now,
        },
    );
    assert_eq!(states(&outs2), 0);
    assert_eq!(sim.pos(), 4_400);
    assert_eq!(sim.room.position_at(sim.now), 6_400);
}

#[test]
fn solo_watcher_stall_pauses_at_stalled_position_instead_of_skipping_ahead() {
    let mut sim = Sim::playing_with(&["a"]);
    sim.advance(10_000);
    // Stalls at 10_000 ms; after STALL_GRACE (2_000 ms) the room pauses at 10_000 ms, not 12_000 ms.
    sim.cmd(
        "a",
        Command::Buffering {
            position_ms: 10_000,
        },
    );
    sim.advance(STALL_GRACE);
    sim.event(Event::Tick);
    assert!(is_waiting_resume(&sim));
    assert_eq!(sim.snap().position_ms, 10_000);
}

#[test]
fn next_episode_waits_for_every_watching_member_including_joining_and_here_during_wait() {
    // Member b joined mid-episode (Gate::Joining) and is watching alongside a.
    let mut sim = Sim::playing_with(&["a"]);
    sim.join("b");
    assert_eq!(sim.gate_of("b"), Gate::Joining);

    // Host clicks Next episode (set_item while Playing): room waits for BOTH a and b, then plays.
    sim.set_item("a", next_item(&[], true));
    assert!(is_waiting_resume(&sim));
    assert_eq!(sim.gate_of("b"), Gate::Normal);
    assert_eq!(
        sim.snap().waiting_on,
        vec!["a".to_string(), "b".to_string()]
    );
    sim.ready("a");
    // Must stay Waiting until b is ready too.
    assert!(is_waiting_resume(&sim));
    assert_eq!(sim.snap().waiting_on, vec!["b".to_string()]);
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Playing);

    // A member who was idle (watching = false) and opens the player while the room is Waiting for
    // the next episode joins the gate as Normal and is waited on before playback starts.
    sim.join_only("c");
    assert!(!sim.room.member("c").unwrap().watching);
    sim.advance(DURATION);
    sim.event(Event::Tick);
    sim.candidate(next_item(&[], true));
    sim.cmd("a", Command::NextNow);
    assert!(is_waiting_resume(&sim));
    sim.cmd("c", Command::Here);
    assert_eq!(sim.gate_of("c"), Gate::Normal);
    assert!(sim.snap().waiting_on.contains(&"c".to_string()));
    sim.ready("a");
    sim.ready("b");
    assert!(is_waiting_resume(&sim));
    assert_eq!(sim.snap().waiting_on, vec!["c".to_string()]);
    sim.ready("c");
    assert_eq!(sim.snap().phase, Phase::Playing);
}
