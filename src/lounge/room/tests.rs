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

    fn rtt(&mut self, member: &str, ms: i64) {
        self.event(Event::Rtt {
            member: member.into(),
            rtt: Duration(ms * MILLISECOND.0),
        });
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

#[test]
fn new_room_waits_then_host_ready_pauses() {
    let mut sim = Sim::new();
    let s = sim.snap();
    assert_eq!(s.rev, 1);
    assert_eq!(
        s.phase,
        Phase::Waiting {
            resume: false,
            deadline: Timestamp(T0 + 5_000)
        }
    );
    assert_eq!(s.anchor, Timestamp(T0));
    assert_eq!(sim.room.next_wake(), Some(Timestamp(T0 + 5_000)));

    let outs = sim.join_only("a");
    assert_eq!(states(&outs), 0);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.rev(), 1);
    assert_eq!(sim.room.member("a").unwrap().gate, Gate::Joining);
    let outs = sim.cmd("a", Command::Here);
    assert_eq!(states(&outs), 0);
    assert_eq!(members_outs(&outs), 1, "watching shows in members");
    assert_eq!(
        sim.snap().phase,
        Phase::Waiting {
            resume: false,
            deadline: Timestamp(T0 + 5_000)
        }
    );

    let outs = sim.ready("a");
    assert_eq!(states(&outs), 1);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.room.member("a").unwrap().gate, Gate::Normal);
    assert_eq!(sim.snap().phase, Phase::Paused);
    assert_eq!(sim.room.next_wake(), None);
}

#[test]
fn start_position_is_clamped() {
    assert_eq!(Sim::with(Settings::default(), -5).pos(), 0);
    assert_eq!(Sim::with(Settings::default(), DURATION + 9).pos(), DURATION);
}

#[test]
fn position_at_respects_anchor_and_duration() {
    let mut sim = Sim::with(Settings::default(), 10_000);
    sim.join("a");
    sim.ready("a");
    sim.play("a");
    let s = sim.snap();
    assert_eq!(s.phase, Phase::Playing);
    assert_eq!(s.anchor, Timestamp(T0 + 300));
    assert_eq!(sim.room.position_at(Timestamp(T0)), 10_000);
    assert_eq!(sim.room.position_at(Timestamp(T0 + 300)), 10_000);
    assert_eq!(sim.room.position_at(Timestamp(T0 + 1_300)), 11_000);
    assert_eq!(sim.room.position_at(Timestamp(T0 + 10_000_000)), DURATION);
}

fn lead_for(rtt: i64) -> i64 {
    let mut sim = Sim::paused_with(&["a", "b"]);
    sim.rtt("a", rtt / 2);
    sim.rtt("b", rtt);
    sim.play("a");
    let s = sim.snap();
    assert_eq!(s.phase, Phase::Playing);
    s.anchor.0 - sim.now.0
}

#[test]
fn play_lead_follows_the_slowest_rtt() {
    assert_eq!(lead_for(100), 300);
    assert_eq!(lead_for(1000), 1000);
    assert_eq!(lead_for(4000), 1500);
}

#[test]
fn seek_during_play_waits_for_everyone() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let before = sim.rev();
    let outs = sim.seek("a", 90_000);
    assert_eq!(states(&outs), 1);
    let s = sim.snap();
    assert_eq!(s.rev, before + 1);
    assert_eq!(s.position_ms, 90_000);
    assert!(matches!(s.phase, Phase::Waiting { resume: true, .. }));
    assert_eq!(s.waiting_on, vec!["a".to_string(), "b".to_string()]);

    let outs = sim.ready("a");
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.snap().waiting_on, vec!["b".to_string()]);
    assert_eq!(sim.snap().rev, before + 1);

    sim.rtt("b", 700);
    let outs = sim.ready("b");
    assert_eq!(states(&outs), 1);
    let s = sim.snap();
    assert_eq!(s.phase, Phase::Playing);
    assert_eq!(s.position_ms, 90_000);
    assert_eq!(s.anchor, Timestamp(sim.now.0 + 700));
    assert!(s.waiting_on.is_empty());
}

#[test]
fn seek_clamps_the_target() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.seek("a", -4);
    assert_eq!(sim.pos(), 0);
    sim.advance(1_000);
    sim.seek("a", DURATION * 2);
    assert_eq!(sim.pos(), DURATION);
}

#[test]
fn gate_timeout_moves_slow_members_to_catch_up() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", 5_000);
    sim.ready("a");
    let deadline = match sim.snap().phase {
        Phase::Waiting { deadline, .. } => deadline,
        p => panic!("{p:?}"),
    };
    assert_eq!(sim.room.next_wake(), Some(deadline));

    sim.advance(4_999);
    let rev = sim.rev();
    assert!(sim.event(Event::Tick).is_empty());
    assert_eq!(sim.rev(), rev);

    sim.advance(1);
    assert_eq!(sim.now, deadline);
    let outs = sim.event(Event::Tick);
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.snap().phase, Phase::Playing);
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::CatchUp);
    assert_eq!(sim.room.member("a").unwrap().gate, Gate::Normal);

    // b no longer holds later gates.
    sim.advance(1_000);
    sim.seek("a", 7_000);
    assert_eq!(sim.snap().waiting_on, vec!["a".to_string()]);
    sim.ready("a");
    assert_eq!(sim.snap().phase, Phase::Playing);
}

#[test]
fn stale_or_distant_ready_is_ignored() {
    let mut sim = Sim::new();
    sim.join("a");
    let rev = sim.rev();
    assert!(sim
        .cmd(
            "a",
            Command::Ready {
                rev: rev - 1,
                position_ms: 0
            }
        )
        .is_empty());
    assert!(sim
        .cmd(
            "a",
            Command::Ready {
                rev,
                position_ms: 600
            }
        )
        .is_empty());
    assert_eq!(sim.room.member("a").unwrap().gate, Gate::Joining);
    assert!(!sim
        .cmd(
            "a",
            Command::Ready {
                rev,
                position_ms: 500
            }
        )
        .is_empty());
}

#[test]
fn ready_is_ignored_while_playing() {
    let mut sim = Sim::playing_with(&["a"]);
    let rev = sim.rev();
    assert!(sim
        .cmd(
            "a",
            Command::Ready {
                rev,
                position_ms: 0
            }
        )
        .is_empty());
}

#[test]
fn repeated_ready_emits_nothing_when_paused() {
    let mut sim = Sim::paused_with(&["a"]);
    assert!(sim.ready("a").is_empty());
}

#[test]
fn away_member_does_not_block_the_gate() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    sim.play("a");
    sim.advance(2_000);
    sim.seek("a", 1_000);
    sim.ready("a");
    assert!(matches!(
        sim.snap().phase,
        Phase::Waiting { resume: true, .. }
    ));

    let outs = sim.event(Event::Disconnect { member: "b".into() });
    assert_eq!(states(&outs), 1);
    assert_eq!(
        sim.room.member("b").unwrap().conn,
        Conn::Away { since: sim.now }
    );
    assert_eq!(sim.snap().phase, Phase::Playing);
}

#[test]
fn disconnect_that_does_not_pass_the_gate_keeps_the_rev() {
    let mut sim = Sim::paused_with(&["a", "b", "c"]);
    sim.seek("a", 1_000);
    sim.ready("a");
    let rev = sim.rev();
    let outs = sim.event(Event::Disconnect { member: "b".into() });
    // waiting_on shrank: the same rev, a new state, and a member change.
    assert_eq!(states(&outs), 1);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.rev(), rev);
    // a stayed ready across the bump; only c is outstanding.
    assert_eq!(sim.snap().waiting_on, vec!["c".to_string()]);
    assert!(sim
        .event(Event::Disconnect { member: "b".into() })
        .is_empty());
}

#[test]
fn reconnect_rejoins_through_joining() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    sim.event(Event::Disconnect { member: "b".into() });
    sim.join("b");
    let m = sim.room.member("b").unwrap();
    assert_eq!(
        (m.conn, m.gate, m.ready_rev),
        (Conn::Connected, Gate::Joining, None)
    );
    sim.ready("b");
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Normal);
}

#[test]
fn unknown_members_are_ignored() {
    let mut sim = Sim::paused_with(&["a"]);
    let rev = sim.rev();
    assert!(sim.play("zed").is_empty());
    assert!(sim.seek("zed", 5).is_empty());
    assert!(sim
        .event(Event::Disconnect {
            member: "zed".into()
        })
        .is_empty());
    sim.rtt("zed", 5);
    assert_eq!(sim.rev(), rev);
}

#[test]
fn rtt_changes_no_rev() {
    let mut sim = Sim::paused_with(&["a"]);
    let rev = sim.rev();
    sim.rtt("a", 250);
    assert_eq!(sim.rev(), rev);
    assert_eq!(
        sim.room.member("a").unwrap().rtt,
        Duration(250 * MILLISECOND.0)
    );
}

#[test]
fn seeks_within_the_debounce_merge() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", 10_000);
    let first = sim.snap();
    sim.advance(100);
    let outs = sim.seek("b", 20_000);
    assert_eq!(states(&outs), 1);
    let s = sim.snap();
    assert_eq!(s.position_ms, 20_000);
    assert_eq!(s.rev, first.rev + 1);
    assert_eq!(s.phase, first.phase);
}

#[test]
fn merged_seek_clears_ready_flags() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", 10_000);
    sim.ready("a");
    sim.advance(100);
    sim.seek("a", 20_000);
    assert_eq!(
        sim.snap().waiting_on,
        vec!["a".to_string(), "b".to_string()]
    );
}

#[test]
fn seeks_apart_restart_the_deadline() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", 10_000);
    let first = sim.snap().phase;
    sim.advance(300);
    sim.seek("a", 20_000);
    let second = sim.snap().phase;
    match (first, second) {
        (Phase::Waiting { deadline: d1, .. }, Phase::Waiting { deadline: d2, .. }) => {
            assert_eq!(d2.0 - d1.0, 300);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn merged_seek_keeps_the_first_deadline() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", 10_000);
    let first = sim.snap().phase;
    sim.advance(100);
    sim.seek("a", 20_000);
    assert_eq!(sim.snap().phase, first);
}

#[test]
fn seek_while_paused_keeps_resume_false() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.seek("a", 3_000);
    assert!(matches!(
        sim.snap().phase,
        Phase::Waiting { resume: false, .. }
    ));
    sim.ready("a");
    assert_eq!(sim.snap().phase, Phase::Paused);
    assert_eq!(sim.pos(), 3_000);
}

fn pile_up() -> Sim {
    let mut sim = Sim::playing_with(&["a", "b", "c", "d"]);
    // Every member saw the Playing rev.
    let seen = sim.rev();
    let before = sim.room.position_at(sim.now);
    let outs = sim.cmd(
        "a",
        Command::Pause {
            seen_rev: seen,
            position_ms: None,
        },
    );
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.rev(), seen + 1);
    assert_eq!(sim.pos(), before);
    for (dt, m) in [(100, "b"), (100, "c")] {
        sim.advance(dt);
        let outs = sim.cmd(
            m,
            Command::Pause {
                seen_rev: seen,
                position_ms: None,
            },
        );
        assert!(outs.is_empty(), "{m}");
    }
    assert_eq!(sim.rev(), seen + 1);
    assert_eq!(sim.snap().phase, Phase::Paused);
    sim
}

#[test]
fn pause_pile_up_is_one_pause() {
    let sim = pile_up();
    assert_eq!(sim.snap().phase, Phase::Paused);
}

#[test]
fn pile_up_play_from_another_member_is_resynced() {
    let mut sim = pile_up();
    sim.advance(600); // 800 ms after the pause
    let outs = sim.cmd(
        "d",
        Command::Play {
            seen_rev: sim.rev() - 1,
        },
    );
    assert_eq!(outs, vec![Out::Resync { member: "d".into() }]);
    assert_eq!(sim.snap().phase, Phase::Paused);
}

#[test]
fn pauser_may_undo_at_once() {
    let mut sim = pile_up();
    sim.advance(300); // 500 ms after the pause
    let outs = sim.play("a");
    assert_eq!(states(&outs), 1);
    assert!(matches!(
        sim.snap().phase,
        Phase::Waiting { resume: true, .. }
    ));
}

#[test]
fn pauser_with_a_stale_rev_is_resynced() {
    let mut sim = pile_up();
    sim.advance(300);
    let outs = sim.cmd(
        "a",
        Command::Play {
            seen_rev: sim.rev() - 1,
        },
    );
    assert_eq!(outs, vec![Out::Resync { member: "a".into() }]);
}

#[test]
fn other_member_may_play_after_the_debounce() {
    let mut sim = pile_up();
    sim.advance(1_300); // 1.5 s after the pause
    let outs = sim.cmd(
        "d",
        Command::Play {
            seen_rev: sim.rev() - 1,
        },
    );
    assert_eq!(states(&outs), 1);
}

#[test]
fn host_control_rejects_other_members() {
    let mut sim = Sim::with(
        Settings {
            control: Control::Host,
            ..Settings::default()
        },
        0,
    );
    sim.join("a");
    sim.join("b");
    sim.ready("a");
    sim.ready("b");
    let before = sim.snap();
    for c in [
        Command::Play {
            seen_rev: before.rev,
        },
        Command::Pause {
            seen_rev: before.rev,
            position_ms: None,
        },
        Command::Seek { position_ms: 5_000 },
    ] {
        let outs = sim.cmd("b", c);
        assert_eq!(
            outs,
            vec![Out::Error {
                member: "b".into(),
                code: "not_allowed"
            }]
        );
    }
    assert_eq!(sim.snap(), before);

    let outs = sim.play("a");
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.snap().phase, Phase::Playing);
}

#[test]
fn acting_host_may_control() {
    let mut sim = host_room(Control::Host);
    sim.event(Event::Disconnect { member: "a".into() });
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().acting_host.as_deref(), Some("b"));
    assert_eq!(states(&sim.play("b")), 1);
}

#[test]
fn pause_clears_ready_and_play_waits_again() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.pause("a");
    assert_eq!(sim.snap().phase, Phase::Paused);
    assert!(sim.room.member("a").unwrap().ready_rev.is_none());
    assert!(sim.room.member("b").unwrap().ready_rev.is_none());

    sim.advance(2_000);
    sim.play("b");
    let s = sim.snap();
    assert!(matches!(s.phase, Phase::Waiting { resume: true, .. }));
    assert_eq!(s.waiting_on, vec!["a".to_string(), "b".to_string()]);
    sim.ready("a");
    assert!(matches!(sim.snap().phase, Phase::Waiting { .. }));
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Playing);
}

#[test]
fn pause_projects_the_position() {
    let mut sim = Sim::playing_with(&["a"]);
    let anchor = sim.snap().anchor;
    let start = sim.pos();
    sim.advance(3_000);
    sim.pause("a");
    assert_eq!(sim.pos(), start + (sim.now.0 - anchor.0));
}

#[test]
fn play_and_pause_while_waiting_toggle_resume() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    sim.seek("a", 1_000);
    // b is not ready: Waiting{resume false}.
    sim.ready("a");
    sim.play("a");
    assert!(matches!(
        sim.snap().phase,
        Phase::Waiting { resume: true, .. }
    ));
    assert!(sim.play("a").is_empty());
    sim.advance(2_000);
    sim.pause("a");
    assert!(matches!(
        sim.snap().phase,
        Phase::Waiting { resume: false, .. }
    ));
    assert!(sim.pause("a").is_empty());
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Paused);
}

#[test]
fn play_from_waiting_passes_when_everyone_is_already_ready() {
    // Seek while paused, everyone ready except nobody: the gate is vacuous.
    let mut sim = Sim::paused_with(&["a"]);
    sim.seek("a", 1_000);
    sim.ready("a"); // gate passes -> Paused again
    assert_eq!(sim.snap().phase, Phase::Paused);
}

#[test]
fn ended_ignores_pause_ready_and_a_seek_to_the_end() {
    // Ended is only reachable by construction here: the test module reaches
    // into the private field.
    let mut sim = Sim::paused_with(&["a"]);
    sim.room.phase = Phase::Ended;
    let rev = sim.rev();
    assert!(sim.pause("a").is_empty());
    assert!(sim.ready("a").is_empty());
    assert!(sim.seek("a", DURATION).is_empty());
    assert_eq!(sim.rev(), rev);
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert_eq!(sim.room.next_wake(), None);
}

#[test]
fn a_seek_back_after_the_end_waits_paused_at_the_target_and_cancels_up_next() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.candidate(next_item(&[], true));
    assert!(sim.snap().up_next.is_some());
    sim.seek("a", 10_000);
    let snap = sim.snap();
    assert!(matches!(snap.phase, Phase::Waiting { resume: false, .. }));
    assert_eq!(snap.position_ms, 10_000);
    assert_eq!(snap.up_next, None);
    sim.ready("a");
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Paused);
    // The old countdown does not switch the title later.
    sim.advance(UP_NEXT);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().item_id.as_deref(), Some("item"));
}

#[test]
fn play_after_the_end_starts_again_from_the_start() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.play("a");
    let snap = sim.snap();
    assert!(matches!(snap.phase, Phase::Waiting { resume: true, .. }));
    assert_eq!(snap.position_ms, 0);
    sim.ready("a");
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Playing);
}

#[test]
fn last_snapshot_matches_snapshot() {
    let mut sim = Sim::new();
    sim.join("a");
    let outs = sim.ready("a");
    assert_eq!(last_snapshot(&outs), Some(sim.snap()));
}

#[test]
fn join_changes_members_not_the_revision() {
    let mut sim = Sim::paused_with(&["a"]);
    let rev = sim.rev();
    let outs = sim.join_only("b");
    assert_eq!(states(&outs), 0);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.rev(), rev);
    match &outs[0] {
        Out::Members(v) => {
            assert_eq!(v.len(), 2);
            assert_eq!(v[1].id, "b");
            assert_eq!(v[1].gate, Gate::Joining);
            assert!(v[1].connected && v[1].own_access && !v[1].stalled);
            assert!(!v[1].watching, "a device starts not watching");
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn promotion_emits_members_and_no_state_when_waiting_on_is_unchanged() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.join("b");
    let rev = sim.rev();
    let outs = sim.ready("b");
    assert_eq!(states(&outs), 0);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.rev(), rev);
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Normal);
}

#[test]
fn promotion_during_a_gate_adds_no_state_when_waiting_on_is_the_same() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.seek("a", 1_000);
    sim.join("b");
    let outs = sim.ready("b");
    // b was not in the gate as Joining and is ready as Normal: waiting_on
    // stays [a].
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(states(&outs), 0);
    assert_eq!(sim.snap().waiting_on, vec!["a".to_string()]);
}

#[test]
fn members_are_listed_by_join_order_then_id() {
    let mut sim = Sim::new();
    sim.join("b");
    sim.join("a");
    sim.advance(10);
    sim.join("c");
    let ids: Vec<_> = sim.room.member_views().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, vec!["a", "b", "c"]);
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

#[test]
fn short_stall_changes_nothing_in_the_room() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let before = sim.snap();
    let outs = sim.buffering("b");
    assert_eq!(states(&outs), 0);
    assert_eq!(members_outs(&outs), 1);
    assert!(sim.room.member_views()[1].stalled);
    assert_eq!(
        sim.room.next_wake(),
        Some(Timestamp(sim.now.0 + STALL_GRACE))
    );
    sim.advance(STALL_GRACE - 1);
    assert!(sim.event(Event::Tick).is_empty());
    let outs = sim.buffered("b");
    assert_eq!(members_outs(&outs), 1);
    assert!(!sim.room.member_views()[1].stalled);
    // Only the end of the item is left to wake for.
    assert_eq!(
        sim.room.next_wake(),
        Some(Timestamp(before.anchor.0 + DURATION - before.position_ms))
    );
    sim.advance(5_000);
    assert!(sim.event(Event::Tick).is_empty());
    assert_eq!(sim.snap(), before);
}

#[test]
fn long_stall_pauses_once_at_the_projected_position() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let rev = sim.rev();
    sim.buffering("b");
    sim.advance(STALL_GRACE);
    let projected = sim.room.position_at(sim.now);
    let outs = sim.event(Event::Tick);
    assert_eq!(states(&outs), 1);
    let s = sim.snap();
    assert_eq!(s.rev, rev + 1);
    assert_eq!(s.position_ms, projected);
    assert_eq!(
        s.phase,
        Phase::Waiting {
            resume: true,
            deadline: Timestamp(sim.now.0 + 5_000)
        }
    );
    assert_eq!(s.waiting_on, vec!["a".to_string(), "b".to_string()]);
    // The same stall is not handled twice.
    sim.advance(1_000);
    assert!(sim.event(Event::Tick).is_empty());
    assert_eq!(sim.rev(), rev + 1);
}

#[test]
fn third_long_stall_in_the_window_moves_to_catch_up_without_pausing() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    for _ in 0..2 {
        sim.long_stall("b");
        assert!(is_waiting_resume(&sim));
        sim.resume(&["a", "b"]);
    }
    let rev = sim.rev();
    let outs = sim.long_stall("b");
    assert_eq!(states(&outs), 0);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.snap().phase, Phase::Playing);
    assert_eq!(sim.rev(), rev);
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::CatchUp);
    // CatchUp members never stall the room again.
    sim.buffering("b");
    assert!(!sim.room.member_views()[1].stalled);
}

#[test]
fn stalls_after_a_quiet_window_count_afresh() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    for _ in 0..2 {
        sim.long_stall("b");
        sim.resume(&["a", "b"]);
    }
    sim.advance(REPEAT_WINDOW);
    sim.long_stall("b");
    assert!(is_waiting_resume(&sim));
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Normal);
    assert_eq!(sim.room.member("b").unwrap().long_stalls.len(), 1);
}

#[test]
fn never_policy_does_not_pause() {
    let mut sim = Sim::with(
        Settings {
            stall_policy: StallPolicy::Never,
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
    let rev = sim.rev();
    for _ in 0..4 {
        let outs = sim.long_stall("b");
        assert_eq!(states(&outs), 0);
        sim.buffered("b");
        sim.advance(100);
    }
    assert_eq!(sim.snap().phase, Phase::Playing);
    assert_eq!(sim.rev(), rev);
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Normal);
}

#[test]
fn always_policy_pauses_every_time() {
    let mut sim = Sim::with(
        Settings {
            stall_policy: StallPolicy::Always,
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
    for _ in 0..4 {
        sim.long_stall("b");
        assert!(is_waiting_resume(&sim));
        sim.resume(&["a", "b"]);
    }
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Normal);
}

#[test]
fn buffering_outside_play_or_normal_is_ignored() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    assert!(sim.buffering("b").is_empty());
    assert_eq!(sim.room.next_wake(), None);

    sim.play("a");
    sim.advance(2_000);
    sim.join("c"); // Joining
    assert!(sim.buffering("c").is_empty());
    sim.event(Event::Disconnect { member: "b".into() });
    assert!(sim.buffering("b").is_empty());
    // c's join prompt is the only wake left; let it expire.
    sim.advance(JOIN_PROMPT);
    sim.event(Event::Tick);
    let snap = sim.snap();
    // Only the end of the item is left to wake for.
    assert_eq!(
        sim.room.next_wake(),
        Some(Timestamp(snap.anchor.0 + DURATION - snap.position_ms))
    );
}

#[test]
fn a_stall_ends_with_the_playing_stretch() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.buffering("b");
    sim.pause("a");
    assert!(!sim.room.member_views()[1].stalled);
    assert_eq!(sim.room.next_wake(), None);
}

#[test]
fn rejoin_gate_moves_catch_up_to_joining() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", 5_000);
    sim.ready("a");
    sim.advance(5_000);
    sim.event(Event::Tick);
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::CatchUp);
    let outs = sim.cmd("b", Command::RejoinGate);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Joining);
    assert!(sim.cmd("b", Command::RejoinGate).is_empty());
    assert!(sim.cmd("a", Command::RejoinGate).is_empty());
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
fn a_short_host_drop_hands_nothing_over() {
    let mut sim = host_room(Control::Host);
    sim.drop_member("a");
    let since = sim.now;
    assert_eq!(
        sim.room.next_wake(),
        Some(Timestamp(since.0 + HANDOFF_DELAY))
    );
    sim.advance(3_000);
    assert!(sim.event(Event::Tick).is_empty());
    assert_eq!(sim.acting(), None);
}

#[test]
fn a_long_host_drop_makes_the_first_joined_member_acting_host() {
    let mut sim = host_room(Control::Host);
    assert!(matches!(
        sim.seek("b", 1_000).as_slice(),
        [Out::Error {
            code: "not_allowed",
            ..
        }]
    ));
    sim.drop_member("a");
    sim.advance(10_000);
    let rev = sim.rev();
    let outs = sim.event(Event::Tick);
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    assert_eq!(sim.rev(), rev + 1);
    assert_eq!(sim.room.next_wake(), None);
    assert_eq!(states(&sim.seek("b", 1_000)), 1);
    assert!(matches!(
        sim.seek("c", 2_000).as_slice(),
        [Out::Error {
            code: "not_allowed",
            ..
        }]
    ));
}

#[test]
fn pass_only_members_are_skipped() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(10);
    sim.join_as("b", "b", false);
    sim.advance(10);
    sim.join("c");
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("c"));
}

#[test]
fn nobody_qualifying_leaves_no_acting_host_and_no_wake() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.join_as("b", "b", false);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting(), None);
    assert_eq!(sim.room.next_wake(), None);
}

#[test]
fn the_acting_host_dropping_passes_the_role_on() {
    let mut sim = host_room(Control::Host);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    sim.drop_member("b");
    sim.advance(4_999);
    assert!(sim.event(Event::Tick).is_empty());
    assert_eq!(sim.acting().as_deref(), Some("b"));
    sim.advance(1);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("c"));
    sim.drop_member("c");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting(), None);
}

#[test]
fn the_host_returning_clears_the_acting_host_at_once() {
    let mut sim = host_room(Control::Host);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    let rev = sim.rev();
    let outs = sim.join("a");
    assert_eq!(sim.acting(), None);
    assert_eq!(sim.rev(), rev + 1);
    assert_eq!(states(&outs), 1);
}

#[test]
fn a_second_host_device_keeps_the_host_present() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(10);
    sim.join_as("a2", "u-host", true);
    sim.advance(10);
    sim.join("b");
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
fn transfer_acting_needs_the_acting_host_and_an_eligible_target() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(10);
    sim.join("b");
    sim.join("c");
    sim.join_as("d", "d", false);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));

    let to = |m: &str| Command::TransferActing { member: m.into() };
    assert_eq!(
        sim.cmd("c", to("c")),
        vec![Out::Error {
            member: "c".into(),
            code: "not_allowed"
        }]
    );
    assert_eq!(
        sim.cmd("b", to("d")),
        vec![Out::Error {
            member: "b".into(),
            code: "not_eligible"
        }]
    );
    assert_eq!(
        sim.cmd("b", to("a")),
        vec![Out::Error {
            member: "b".into(),
            code: "not_eligible"
        }]
    );
    let rev = sim.rev();
    let outs = sim.cmd("b", to("c"));
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.acting().as_deref(), Some("c"));
    assert_eq!(sim.rev(), rev + 1);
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

#[test]
fn kick_re_checks_the_gate() {
    let mut sim = host_room(Control::Everyone);
    sim.seek("a", 1_000);
    sim.ready("a");
    sim.ready("b");
    assert_eq!(sim.snap().waiting_on, vec!["c".to_string()]);
    let outs = sim.cmd("a", Command::Kick { member: "c".into() });
    assert_eq!(states(&outs), 1);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(sim.snap().phase, Phase::Paused);
}

#[test]
fn transfer_makes_another_user_host_for_good() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.join("b");
    sim.join_as("p", "p", false);
    let to = |m: &str| Command::Transfer { member: m.into() };
    assert!(matches!(
        sim.cmd("b", to("b")).as_slice(),
        [Out::Error {
            code: "not_allowed",
            ..
        }]
    ));
    assert!(matches!(
        sim.cmd("a", to("p")).as_slice(),
        [Out::Error {
            code: "not_eligible",
            ..
        }]
    ));
    assert!(matches!(
        sim.cmd("a", to("a")).as_slice(),
        [Out::Error {
            code: "not_eligible",
            ..
        }]
    ));
    let rev = sim.rev();
    let outs = sim.cmd("a", to("b"));
    assert_eq!(states(&outs), 1);
    let s = sim.snap();
    assert_eq!((s.host.as_str(), s.rev), ("b", rev + 1));
    assert_eq!(s.acting_host, None);
    // The old host dropping no longer matters; the new host dropping does.
    sim.drop_member("a");
    sim.advance(60_000);
    sim.event(Event::Tick);
    assert_eq!(sim.acting(), None);
    sim.drop_member("b");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting(), None); // a is Away, p has only a pass
    sim.join("a");
    assert_eq!(sim.snap().host, "b");
    sim.drop_member("b");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("a"));
}

#[test]
fn host_leaving_hands_over_to_the_acting_hosts_user() {
    let mut sim = host_room(Control::Host);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    let rev = sim.rev();
    let outs = sim.cmd("a", Command::Leave);
    assert_eq!(states(&outs), 1);
    assert_eq!(members_outs(&outs), 1);
    let s = sim.snap();
    assert_eq!(s.host, "b");
    assert_eq!(s.acting_host, None);
    assert_eq!(s.rev, rev + 1);
    assert!(sim.room.member("a").is_none());
}

#[test]
fn host_leaving_without_an_acting_host_prefers_connected_members() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(10);
    sim.join("b");
    sim.advance(10);
    sim.join("c");
    sim.drop_member("b");
    sim.cmd("a", Command::Leave);
    assert_eq!(sim.snap().host, "c");

    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(10);
    sim.join_as("b", "b", false);
    sim.advance(10);
    sim.join("c");
    sim.drop_member("c");
    sim.cmd("a", Command::Leave);
    assert_eq!(sim.snap().host, "c");
}

#[test]
fn a_non_host_leaving_removes_all_their_devices() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.join_as("b1", "b", true);
    sim.join_as("b2", "b", true);
    let rev = sim.rev();
    let outs = sim.cmd("b1", Command::Leave);
    assert_eq!(members_outs(&outs), 1);
    assert_eq!(states(&outs), 0);
    assert_eq!(sim.rev(), rev);
    assert!(sim.room.member("b1").is_none() && sim.room.member("b2").is_none());
}

#[test]
fn the_last_own_access_member_leaving_ends_the_room() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.join_as("p", "p", false);
    let outs = sim.cmd("a", Command::Leave);
    assert!(outs.contains(&Out::Ended { reason: "no_host" }));
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert!(sim.join("z").is_empty());
    assert!(sim.play("p").is_empty());
    assert!(sim.event(Event::Tick).is_empty());
    assert_eq!(sim.room.next_wake(), None);
}

// ---- late joiners ----

fn last_prompt(outs: &[Out]) -> Option<Vec<MemberId>> {
    outs.iter().rev().find_map(|o| match o {
        Out::JoinPrompt { members } => Some(members.clone()),
        _ => None,
    })
}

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
fn a_late_joiner_gets_the_prompt_and_the_room_does_not_change() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let rev = sim.rev();
    let outs = sim.join("c");
    assert_eq!(last_prompt(&outs), Some(vec!["c".to_string()]));
    assert_eq!(states(&outs), 0);
    assert_eq!(sim.rev(), rev);
    assert_eq!(sim.snap().phase, Phase::Playing);
}

#[test]
fn in_sync_within_tolerance_makes_the_joiner_normal_and_withdraws_the_prompt() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    sim.advance(1_000);
    let outs = sim.in_sync("c", 400);
    assert_eq!(sim.gate_of("c"), Gate::Normal);
    assert!(outs.iter().any(|o| matches!(o, Out::Members(_))));
    assert_eq!(last_prompt(&outs), Some(Vec::new()));
}

#[test]
fn in_sync_off_by_600_ms_is_resynced() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    let outs = sim.in_sync("c", 600);
    assert_eq!(sim.gate_of("c"), Gate::Joining);
    assert!(outs
        .iter()
        .any(|o| matches!(o, Out::Resync { member } if member == "c")));
}

#[test]
fn a_short_reconnect_gets_no_prompt_and_a_long_one_does() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.drop_member("b");
    sim.advance(10_000);
    let outs = sim.join("b");
    assert_eq!(last_prompt(&outs), None);
    assert_eq!(sim.gate_of("b"), Gate::Joining);

    sim.in_sync("b", 0);
    sim.drop_member("b");
    sim.advance(40_000);
    let outs = sim.join("b");
    assert_eq!(last_prompt(&outs), Some(vec!["b".to_string()]));
}

#[test]
fn restarting_makes_a_joiner_without_a_prompt() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let outs = sim.cmd("b", Command::Restarting);
    assert_eq!(sim.gate_of("b"), Gate::Joining);
    assert_eq!(last_prompt(&outs), None);
}

#[test]
fn rejoin_gate_opens_the_prompt() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.room.members.get_mut("b").unwrap().gate = Gate::CatchUp;
    let outs = sim.cmd("b", Command::RejoinGate);
    assert_eq!(last_prompt(&outs), Some(vec!["b".to_string()]));
}

#[test]
fn the_prompt_expires_after_ten_seconds() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    let wake = sim.room.next_wake().unwrap();
    assert_eq!(wake.0, sim.now.0 + JOIN_PROMPT);
    sim.advance(JOIN_PROMPT);
    let outs = sim.event(Event::Tick);
    assert_eq!(last_prompt(&outs), Some(Vec::new()));
    assert_eq!(sim.gate_of("c"), Gate::Joining);
}

#[test]
fn wait_for_opens_a_thirty_second_gate_with_the_joiner_in_it() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    let at = sim.room.position_at(sim.now);
    let rev = sim.rev();
    let outs = sim.cmd("a", Command::WaitFor { member: "c".into() });
    let snap = sim.snap();
    assert_eq!(
        snap.phase,
        Phase::Waiting {
            resume: true,
            deadline: Timestamp(sim.now.0 + JOIN_WAIT_TIMEOUT)
        }
    );
    assert_eq!(snap.position_ms, at);
    assert_eq!(snap.rev, rev + 1);
    assert!(snap.waiting_on.contains(&"c".to_string()));
    assert_eq!(last_prompt(&outs), Some(Vec::new()));

    sim.ready("a");
    sim.ready("b");
    assert!(matches!(sim.snap().phase, Phase::Waiting { .. }));
    sim.ready("c");
    assert_eq!(sim.snap().phase, Phase::Playing);
    assert_eq!(sim.gate_of("c"), Gate::Normal);
}

#[test]
fn a_joiner_not_ready_at_the_deadline_stays_joining_and_the_room_plays() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    sim.cmd("a", Command::WaitFor { member: "c".into() });
    sim.ready("a");
    sim.ready("b");
    sim.advance(JOIN_WAIT_TIMEOUT);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().phase, Phase::Playing);
    assert_eq!(sim.gate_of("c"), Gate::Joining);
    assert!(sim.room.waited_for.is_empty());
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

#[test]
fn only_a_host_may_wait_for_a_joiner_or_resume() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    let outs = sim.cmd("b", Command::WaitFor { member: "c".into() });
    assert!(has_error(&outs, "not_allowed"));
    let outs = sim.cmd("a", Command::WaitFor { member: "b".into() });
    assert!(has_error(&outs, "not_eligible"));
    let outs = sim.cmd("b", Command::ResumeNow);
    assert!(has_error(&outs, "not_allowed"));
    assert_eq!(sim.snap().phase, Phase::Playing);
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

#[test]
fn reaching_the_duration_ends_the_item_and_asks_for_the_next() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let snap = sim.snap();
    assert_eq!(
        sim.room.next_wake(),
        Some(Timestamp(snap.anchor.0 + DURATION - snap.position_ms))
    );
    let rev = snap.rev;
    sim.advance(DURATION);
    let outs = sim.event(Event::Tick);
    assert!(has_out(&outs, |o| matches!(o, Out::NeedNext)));
    let snap = sim.snap();
    assert_eq!(snap.phase, Phase::Ended);
    assert_eq!(snap.position_ms, DURATION);
    assert_eq!(snap.rev, rev + 1);
    assert_eq!(sim.room.next_wake(), None);
}

#[test]
fn seeking_to_the_end_ends_the_item_without_a_gate() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let outs = sim.seek("a", DURATION - 500);
    assert!(has_out(&outs, |o| matches!(o, Out::NeedNext)));
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert_eq!(sim.snap().position_ms, DURATION);
}

#[test]
fn a_candidate_with_full_access_starts_the_countdown_and_the_switch() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    let rev = sim.rev();
    sim.candidate(next_item(&[], true));
    let up = sim.snap().up_next.unwrap();
    assert_eq!(up.item_id, "item2");
    assert_eq!(up.at, Some(Timestamp(sim.now.0 + UP_NEXT)));
    assert_eq!(sim.rev(), rev + 1);
    assert_eq!(sim.room.next_wake(), up.at);

    sim.advance(UP_NEXT);
    sim.event(Event::Tick);
    let snap = sim.snap();
    assert_eq!(snap.item_id.as_deref(), Some("item2"));
    assert_eq!(snap.file_id.as_deref(), Some("file2"));
    assert_eq!(snap.position_ms, 0);
    assert_eq!(snap.up_next, None);
    assert!(matches!(snap.phase, Phase::Waiting { resume: true, .. }));
    sim.ready("a");
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Playing);
}

#[test]
fn cancel_next_keeps_the_room_ended() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.candidate(next_item(&[], true));
    sim.cmd("b", Command::CancelNext);
    assert_eq!(sim.snap().up_next, None);
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert_eq!(sim.room.next_wake(), None);
}

#[test]
fn next_now_switches_at_once() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.candidate(next_item(&[], true));
    sim.cmd("b", Command::NextNow);
    assert_eq!(sim.snap().item_id.as_deref(), Some("item2"));
    assert!(matches!(
        sim.snap().phase,
        Phase::Waiting { resume: true, .. }
    ));
}

#[test]
fn members_without_access_hold_the_countdown_until_the_host_decides() {
    let mut sim = Sim::ended_with(&["a", "b", "c"]);
    let outs = sim.candidate(next_item(&["c"], true));
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::SharePrompt { kind: "next", users, item_id } if users.iter().map(|u| u.user_id.as_str()).collect::<Vec<_>>() == ["c"] && item_id == "item2"
    )));
    assert_eq!(sim.snap().up_next.unwrap().at, None);
    assert_eq!(sim.room.next_wake(), None);
    sim.cmd("a", Command::NextNow);
    assert_eq!(sim.snap().item_id.as_deref(), Some("item"));

    // Only a host may decide.
    let outs = sim.cmd(
        "b",
        Command::NextDecision {
            choice: NextChoice::Share,
        },
    );
    assert!(has_error(&outs, "not_allowed"));

    sim.cmd(
        "a",
        Command::NextDecision {
            choice: NextChoice::Share,
        },
    );
    assert!(sim.snap().up_next.unwrap().at.is_some());
    sim.cmd("a", Command::NextNow);
    assert!(sim.room.has_pass("c"));
    assert!(sim.room.member("c").is_some());
}

#[test]
fn continuing_without_them_removes_those_users() {
    let mut sim = Sim::ended_with(&["a", "b", "c"]);
    sim.candidate(next_item(&["c"], true));
    let outs = sim.cmd(
        "a",
        Command::NextDecision {
            choice: NextChoice::Without,
        },
    );
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Removed { user_id, reason: "no_access" } if user_id == "c"
    )));
    assert!(sim.room.member("c").is_none());
    assert!(sim.snap().up_next.unwrap().at.is_some());
}

#[test]
fn stopping_clears_the_up_next_item() {
    let mut sim = Sim::ended_with(&["a", "b", "c"]);
    sim.candidate(next_item(&["c"], true));
    sim.cmd(
        "a",
        Command::NextDecision {
            choice: NextChoice::Stop,
        },
    );
    assert_eq!(sim.snap().up_next, None);
    assert_eq!(sim.snap().phase, Phase::Ended);
}

#[test]
fn a_host_without_access_ends_the_room_unless_someone_acts_for_them() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    let outs = sim.candidate(next_item(&[], false));
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Ended {
            reason: "host_no_access"
        }
    )));
    assert!(sim.event(Event::Tick).is_empty());

    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert!(sim.acting().is_some());
    sim.advance(DURATION);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().phase, Phase::Ended);
    let outs = sim.candidate(next_item(&[], false));
    assert!(!has_out(&outs, |o| matches!(o, Out::Ended { .. })));
    assert_eq!(sim.snap().up_next, None);
}

#[test]
fn auto_next_off_or_no_candidate_stays_ended() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.room.settings.auto_next = false;
    sim.candidate(next_item(&[], true));
    assert_eq!(sim.snap().up_next, None);

    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.event(Event::NextCandidate(None));
    assert_eq!(sim.snap().up_next, None);
    assert_eq!(sim.snap().phase, Phase::Ended);
}

// ---- settings, invites and access ----

fn patch() -> SettingsPatch {
    SettingsPatch::default()
}

impl Sim {
    fn join_code(&mut self, member: &str, user: &str) -> Vec<Out> {
        self.event(Event::Join {
            member: member.into(),
            user_id: user.into(),
            name: member.into(),
            caps: Caps { rate: true },
            own_access: true,
            via_code: true,
        })
    }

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
fn settings_are_changed_by_hosts_only() {
    let mut sim = host_room(Control::Everyone);
    let rev = sim.rev();
    let outs = sim.set(
        "c",
        SettingsPatch {
            name: Some("Nope".into()),
            ..patch()
        },
    );
    assert!(has_error(&outs, "not_allowed"));
    assert_eq!(sim.rev(), rev);

    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    let rev = sim.rev();
    let outs = sim.set(
        "b",
        SettingsPatch {
            name: Some("  Movie night ".into()),
            control: Some(Control::Host),
            auto_next: Some(false),
            max_members: Some(10),
            gate_timeout: Some(Duration(10 * SECOND.0)),
            ..patch()
        },
    );
    assert!(has_out(&outs, |o| matches!(o, Out::State(_))));
    let snap = sim.snap();
    assert_eq!(snap.rev, rev + 1);
    assert_eq!(snap.settings.name, "Movie night");
    assert_eq!(snap.settings.control, Control::Host);
    assert!(!snap.settings.auto_next);
    assert_eq!(snap.settings.max_members, 10);
    assert_eq!(snap.settings.gate_timeout, Duration(10 * SECOND.0));
}

#[test]
fn invalid_settings_change_nothing() {
    let mut sim = host_room(Control::Everyone);
    let before = sim.snap();
    let bad = [
        SettingsPatch {
            max_members: Some(1),
            ..patch()
        },
        SettingsPatch {
            max_members: Some(17),
            ..patch()
        },
        SettingsPatch {
            max_members: Some(2), // three users are in the room
            ..patch()
        },
        SettingsPatch {
            gate_timeout: Some(Duration(2 * SECOND.0)),
            ..patch()
        },
        SettingsPatch {
            gate_timeout: Some(Duration(31 * SECOND.0)),
            ..patch()
        },
        SettingsPatch {
            name: Some(String::new()),
            ..patch()
        },
        SettingsPatch {
            name: Some("ok".into()),
            gate_timeout: Some(Duration(2 * SECOND.0)),
            ..patch()
        },
    ];
    for p in bad {
        let outs = sim.set("a", p);
        assert!(has_error(&outs, "invalid"));
        assert_eq!(sim.snap(), before);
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
fn a_code_join_invites_and_leaving_keeps_the_invite_but_a_kick_drops_it() {
    let mut sim = host_room(Control::Everyone);
    sim.access(Access::Closed);
    sim.join_code("x", "x");
    assert_eq!(sim.decision("y"), JoinDecision::NeedCode);
    sim.cmd("x", Command::Leave);
    assert_eq!(sim.decision("x"), JoinDecision::Allow);

    sim.join_as("x", "x", true);
    sim.cmd("a", Command::Kick { member: "x".into() });
    assert_eq!(sim.decision("x"), JoinDecision::NeedCode);
}

#[test]
fn list_entries_follow_access_and_invites() {
    let mut sim = host_room(Control::Everyone);
    let open = sim.room.list_entry("x", true).unwrap();
    assert_eq!(open.join, ListJoin::Open);
    assert!(open.show_title && !open.full);
    assert_eq!(sim.room.list_entry("x", false), None);

    sim.access(Access::Closed);
    let locked = sim.room.list_entry("x", true).unwrap();
    assert_eq!(locked.join, ListJoin::Locked);
    assert!(!locked.show_title);
    assert_eq!(
        sim.room.list_entry("b", true).unwrap().join,
        ListJoin::Invited
    );

    sim.access(Access::Hidden);
    assert_eq!(sim.room.list_entry("x", true), None);
    sim.cmd(
        "a",
        Command::Invite {
            user_ids: vec!["x".into()],
        },
    );
    let invited = sim.room.list_entry("x", true).unwrap();
    assert_eq!(invited.join, ListJoin::Invited);
    assert!(invited.show_title);
}

#[test]
fn a_join_request_is_answered_by_the_host() {
    let mut sim = host_room(Control::Everyone);
    let outs = sim.event(Event::JoinRequest {
        user_id: "x".into(),
        name: "Xi".into(),
    });
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::SharePrompt { kind: "join", users, item_id } if users.len() == 1 && users[0].user_id == "x" && users[0].name == "Xi" && item_id == "item"
    )));
    let outs = sim.cmd(
        "b",
        Command::ShareDecision {
            user_id: "x".into(),
            allow: true,
        },
    );
    assert!(has_error(&outs, "not_allowed"));
    let outs = sim.cmd(
        "a",
        Command::ShareDecision {
            user_id: "x".into(),
            allow: true,
        },
    );
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::JoinApproved { user_id } if user_id == "x"
    )));
    assert!(sim.room.has_pass("x"));
    assert_eq!(
        sim.room.join_decision("x", false, true),
        JoinDecision::Allow
    );
    assert_eq!(sim.room.next_wake(), None);

    sim.event(Event::JoinRequest {
        user_id: "y".into(),
        name: "Yo".into(),
    });
    let outs = sim.cmd(
        "a",
        Command::ShareDecision {
            user_id: "y".into(),
            allow: false,
        },
    );
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::JoinDenied { user_id } if user_id == "y"
    )));
    assert!(!sim.room.has_pass("y"));
}

#[test]
fn a_join_request_times_out_after_sixty_seconds() {
    let mut sim = host_room(Control::Everyone);
    sim.event(Event::JoinRequest {
        user_id: "x".into(),
        name: "Xi".into(),
    });
    assert_eq!(sim.room.next_wake(), Some(Timestamp(sim.now.0 + 60_000)));
    sim.advance(59_999);
    assert!(sim.event(Event::Tick).is_empty());
    sim.advance(1);
    let outs = sim.event(Event::Tick);
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::JoinDenied { user_id } if user_id == "x"
    )));
    assert!(sim.event(Event::Tick).is_empty());
}

#[test]
fn lost_access_removes_a_member_unless_they_hold_a_pass() {
    let mut sim = host_room(Control::Everyone);
    let outs = sim.event(Event::AccessChanged {
        user_id: "c".into(),
        own_access: false,
    });
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Removed { user_id, reason: "access_revoked" } if user_id == "c"
    )));
    assert!(sim.room.member("c").is_none());

    sim.cmd(
        "a",
        Command::Share {
            user_ids: vec!["b".into()],
        },
    );
    let outs = sim.event(Event::AccessChanged {
        user_id: "b".into(),
        own_access: false,
    });
    assert!(!has_out(&outs, |o| matches!(o, Out::Removed { .. })));
    assert!(!sim.room.member("b").unwrap().own_access);
}

#[test]
fn the_host_losing_access_ends_the_room_and_an_acting_host_is_replaced() {
    let mut sim = host_room(Control::Everyone);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    sim.event(Event::AccessChanged {
        user_id: "b".into(),
        own_access: false,
    });
    assert!(sim.room.member("b").is_none());
    assert_eq!(sim.acting().as_deref(), Some("c"));

    let outs = sim.event(Event::AccessChanged {
        user_id: "u-host".into(),
        own_access: false,
    });
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Ended {
            reason: "host_no_access"
        }
    )));
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert!(sim.event(Event::Tick).is_empty());
}

#[test]
fn a_pass_holder_who_was_acting_host_hands_the_role_on() {
    let mut sim = host_room(Control::Everyone);
    sim.cmd(
        "a",
        Command::Share {
            user_ids: vec!["b".into()],
        },
    );
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    sim.event(Event::AccessChanged {
        user_id: "b".into(),
        own_access: false,
    });
    assert_eq!(sim.acting().as_deref(), Some("c"));
}

#[test]
fn turning_sharing_off_removes_pass_only_members() {
    let mut sim = host_room(Control::Everyone);
    sim.cmd(
        "a",
        Command::Share {
            user_ids: vec!["d".into()],
        },
    );
    sim.join_as("d", "d", false);
    assert!(sim.room.has_pass("d"));
    let outs = sim.event(Event::SharingDisabled);
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Removed { user_id, reason: "sharing_off" } if user_id == "d"
    )));
    assert!(sim.room.member("d").is_none());
    assert!(sim.room.member("b").is_some());
    assert!(!sim.room.has_pass("d"));
}

#[test]
fn a_missing_file_ends_the_room() {
    let mut sim = host_room(Control::Everyone);
    let outs = sim.event(Event::FileGone);
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Ended {
            reason: "file_gone"
        }
    )));
    assert_eq!(sim.snap().phase, Phase::Ended);
}

#[test]
fn a_member_who_cannot_play_never_blocks_a_gate() {
    let mut sim = Sim::paused_with(&["a", "b", "c"]);
    sim.seek("a", 5_000);
    let outs = sim.cmd(
        "c",
        Command::CantPlay {
            reason: "codec".into(),
        },
    );
    assert!(has_out(&outs, |o| matches!(o, Out::Members(_))));
    assert_eq!(
        sim.room.member_views()[2].cant_play.as_deref(),
        Some("codec")
    );
    sim.ready("a");
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Paused);

    // Later gates leave it out too, until its stream restarts.
    sim.seek("a", 9_000);
    assert_eq!(
        sim.snap().waiting_on,
        vec!["a".to_string(), "b".to_string()]
    );
    sim.cmd("c", Command::Restarting);
    assert_eq!(sim.room.member("c").unwrap().cant_play, None);
    assert_eq!(sim.gate_of("c"), Gate::Joining);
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
fn save_keeps_one_member_per_user_with_the_earliest_device() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(1_000);
    sim.join("b");
    sim.advance(1_000);
    sim.event(Event::Join {
        member: "b2".into(),
        user_id: "b".into(),
        name: "second".into(),
        caps: Caps { rate: true },
        own_access: true,
        via_code: false,
    });
    let now = Timestamp(T0 + 9_000);
    let saved = sim.room.save(now);
    assert_eq!(saved.last_active_at, now);
    assert_eq!(saved.created_at, Timestamp(T0));
    let users: Vec<(&str, &str, i64)> = saved
        .members
        .iter()
        .map(|m| (m.user_id.as_str(), m.name.as_str(), m.joined_at.0))
        .collect();
    assert_eq!(users, [("u-host", "a", T0), ("b", "b", T0 + 1_000)]);
}

fn restored(saved: SavedRoom) -> (Room, bool) {
    Room::restore(saved, Timestamp(T0 + 100_000))
}

#[test]
fn a_playing_room_restores_paused_at_the_projected_position() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.advance(10_000);
    let anchor = sim.snap().anchor;
    let start = sim.snap().position_ms;
    let mut saved = sim.room.save(sim.now);
    let (room, ended) = restored(saved.clone());
    assert!(!ended);
    let snap = room.snapshot();
    assert_eq!(snap.phase, Phase::Paused);
    assert_eq!(snap.position_ms, start + (sim.now.0 - anchor.0));
    assert_eq!(snap.rev, saved.rev);
    assert_eq!(snap.acting_host, None);
    // Activity before the anchor keeps the saved position.
    saved.last_active_at = Timestamp(anchor.0 - 10);
    assert_eq!(restored(saved).0.snapshot().position_ms, start);
}

#[test]
fn a_waiting_room_restores_paused_at_its_position() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    sim.seek("a", 42_000);
    assert!(matches!(sim.snap().phase, Phase::Waiting { .. }));
    let (room, ended) = restored(sim.room.save(sim.now));
    assert!(!ended);
    assert_eq!(room.snapshot().phase, Phase::Paused);
    assert_eq!(room.snapshot().position_ms, 42_000);
}

#[test]
fn an_ended_room_restores_ended_and_asks_for_the_next_item() {
    let sim = Sim::ended_with(&["a", "b"]);
    let (room, ended) = restored(sim.room.save(sim.now));
    assert!(ended);
    let snap = room.snapshot();
    assert_eq!(snap.phase, Phase::Ended);
    assert_eq!(snap.up_next, None);
}

#[test]
fn restored_members_are_away_joining_placeholders() {
    let sim = Sim::paused_with(&["a", "b"]);
    let saved = sim.room.save(sim.now);
    let (room, _) = restored(saved.clone());
    let m = room.member("restored:b").expect("placeholder");
    assert_eq!(
        m.conn,
        Conn::Away {
            since: saved.last_active_at
        }
    );
    assert_eq!(m.gate, Gate::Joining);
    assert!(m.own_access);
    assert_eq!(m.joined_at, saved.members[1].joined_at);
    assert!(room.member_views().iter().all(|v| !v.connected));
}

#[test]
fn a_device_replaces_the_restored_placeholder_and_keeps_its_place() {
    let sim = Sim::paused_with(&["a", "b"]);
    let (mut room, _) = restored(sim.room.save(sim.now));
    let b_joined = room.member("restored:b").unwrap().joined_at;
    room.handle(
        Timestamp(T0 + 101_000),
        Event::Join {
            member: "b-dev".into(),
            user_id: "b".into(),
            name: "b".into(),
            caps: Caps { rate: true },
            own_access: true,
            via_code: false,
        },
    );
    assert!(room.member("restored:b").is_none());
    assert_eq!(room.member("b-dev").unwrap().joined_at, b_joined);
    assert!(room.member("restored:u-host").is_some());
}

#[test]
fn acting_host_order_keeps_joined_at_after_restore() {
    let mut sim = Sim::new();
    sim.join("a");
    sim.advance(1_000);
    sim.join("b");
    sim.advance(1_000);
    sim.join("c");
    let (mut room, _) = Room::restore(sim.room.save(sim.now), Timestamp(sim.now.0 + 1_000));
    // Both reconnect soon after the save, before the host handoff delay.
    let t = Timestamp(sim.now.0 + 1_000);
    // c reconnects before b, but b joined first.
    for user in ["c", "b"] {
        room.handle(
            t,
            Event::Join {
                member: format!("{user}-dev"),
                user_id: user.into(),
                name: user.into(),
                caps: Caps { rate: true },
                own_access: true,
                via_code: false,
            },
        );
    }
    let later = Timestamp(sim.now.0 + HANDOFF_DELAY + 1);
    room.handle(later, Event::Tick);
    assert_eq!(room.snapshot().acting_host.as_deref(), Some("b-dev"));
}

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

#[test]
fn an_item_end_clears_the_author_and_next_now_sets_it() {
    let mut sim = Sim::playing_with(&["a"]);
    assert_eq!(sim.snap().changed_by.as_deref(), Some("a"));
    sim.advance(DURATION);
    let outs = sim.event(Event::Tick);
    assert!(has_out(&outs, |o| matches!(o, Out::NeedNext)));
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert_eq!(sim.snap().changed_by, None, "the item ended on its own");
    sim.candidate(next_item(&[], true));
    sim.cmd("a", Command::NextNow);
    assert_eq!(sim.snap().changed_by.as_deref(), Some("a"));
}

// ---- audit additions (plan section 8.1) ----

#[test]
fn a_joiner_during_an_open_gate_is_not_waited_for() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", 5_000);
    let rev = sim.rev();
    sim.join("c");
    assert_eq!(sim.rev(), rev);
    assert_eq!(
        sim.snap().waiting_on,
        vec!["a".to_string(), "b".to_string()]
    );
    sim.ready("a");
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Playing);
    assert_eq!(sim.gate_of("c"), Gate::Joining);
}

#[test]
fn a_late_joiners_stall_counts_only_after_in_sync() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    sim.buffering("c");
    assert!(!sim.room.member_views()[2].stalled, "Joining never stalls");
    sim.advance(1_000);
    sim.in_sync("c", 0);
    assert_eq!(sim.gate_of("c"), Gate::Normal);
    sim.long_stall("c");
    assert!(
        is_waiting_resume(&sim),
        "pause_once: the first long stall pauses"
    );
    assert!(sim.snap().waiting_on.contains(&"c".to_string()));
}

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
fn a_ten_second_drop_keeps_the_member_the_revision_and_the_order() {
    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    let rev = sim.rev();
    let ids =
        |sim: &Sim| -> Vec<String> { sim.room.member_views().into_iter().map(|m| m.id).collect() };
    let before = ids(&sim);
    sim.drop_member("b");
    sim.advance(10_000);
    let outs = sim.event(Event::Tick);
    assert_eq!(states(&outs), 0);
    assert_eq!(ids(&sim), before, "b stays a member while away");
    assert!(!sim.room.member_views()[1].connected);
    let outs = sim.join("b");
    assert_eq!(states(&outs), 0);
    assert_eq!(sim.rev(), rev, "no room change for a short drop");
    assert_eq!(ids(&sim), before);
    assert_eq!(sim.gate_of("b"), Gate::Joining);
    sim.advance(1_000);
    sim.in_sync("b", 0);
    assert_eq!(sim.gate_of("b"), Gate::Normal);
}

#[test]
fn the_item_ends_when_the_projection_reaches_the_duration_not_before() {
    // A device whose stream ends early says nothing the room acts on.
    let mut sim = Sim::playing_with(&["a", "b"]);
    let snap = sim.snap();
    let end = snap.anchor.0 + DURATION - snap.position_ms;
    sim.advance(end - 300 - sim.now.0);
    assert!(sim.event(Event::Tick).is_empty());
    sim.buffering("b");
    sim.advance(299);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().phase, Phase::Playing);
    sim.advance(1);
    let outs = sim.event(Event::Tick);
    assert!(has_out(&outs, |o| matches!(o, Out::NeedNext)));
    assert_eq!(sim.snap().phase, Phase::Ended);
}

#[test]
fn seeking_near_the_end_ends_at_once_and_starts_the_countdown() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", DURATION - 500);
    assert_eq!(sim.snap().phase, Phase::Ended);
    sim.candidate(next_item(&[], true));
    let up = sim.snap().up_next.expect("up next");
    assert_eq!(up.at, Some(Timestamp(sim.now.0 + UP_NEXT)));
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
fn a_next_item_the_acting_host_cannot_access_waits_for_the_host() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    sim.advance(DURATION);
    sim.event(Event::Tick);
    let outs = sim.candidate(next_item(&[], false));
    assert!(!has_out(&outs, |o| matches!(o, Out::Ended { .. })));
    assert_eq!(sim.snap().phase, Phase::Ended);
    assert_eq!(sim.snap().up_next, None);
    assert_eq!(sim.room.next_wake(), None);
    // The host returns and the next look-up is made for them.
    sim.join("a");
    assert_eq!(sim.acting(), None);
    sim.candidate(next_item(&[], true));
    assert!(sim.snap().up_next.unwrap().at.is_some());
}

#[test]
fn a_room_name_is_checked_when_the_host_changes_it() {
    let mut sim = host_room(Control::Everyone);
    let before = sim.snap();
    for bad in ["x".repeat(41), "a\u{7}b".to_string(), "   ".to_string()] {
        let outs = sim.set(
            "a",
            SettingsPatch {
                name: Some(bad),
                ..patch()
            },
        );
        assert!(has_error(&outs, "invalid"));
        assert_eq!(sim.snap(), before);
    }
    sim.set(
        "a",
        SettingsPatch {
            name: Some("x".repeat(40)),
            ..patch()
        },
    );
    assert_eq!(sim.snap().settings.name.len(), 40);
}

#[test]
fn a_freed_slot_lets_the_next_user_join() {
    let mut sim = host_room(Control::Everyone);
    sim.set(
        "a",
        SettingsPatch {
            max_members: Some(3),
            ..patch()
        },
    );
    assert_eq!(sim.decision("x"), JoinDecision::Full);
    sim.cmd("c", Command::Leave);
    assert_eq!(sim.decision("x"), JoinDecision::Allow);
    let outs = sim.join_as("x", "x", true);
    assert!(members_outs(&outs) >= 1);
    assert_eq!(sim.decision("y"), JoinDecision::Full);
}

#[test]
fn passes_survive_the_handoff_the_return_and_a_transfer() {
    let mut sim = host_room(Control::Everyone);
    sim.cmd(
        "a",
        Command::Share {
            user_ids: vec!["d".into()],
        },
    );
    sim.join_as("d", "d", false);
    assert!(sim.room.has_pass("d"));

    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    assert!(sim.room.has_pass("d"), "the handoff keeps the pass");
    // The acting host shares too, with their own grants.
    sim.cmd(
        "b",
        Command::Share {
            user_ids: vec!["e".into()],
        },
    );
    assert!(sim.room.has_pass("e"));

    sim.join("a");
    assert_eq!(sim.acting(), None);
    assert!(sim.room.has_pass("d"), "the host's return keeps the pass");

    sim.cmd("a", Command::Transfer { member: "b".into() });
    assert_eq!(sim.snap().host, "b");
    assert!(sim.room.has_pass("d"), "a transfer keeps the pass");
    assert!(sim.room.member("d").is_some());
}

#[test]
fn a_member_left_alone_with_an_absent_host_is_the_acting_host() {
    let mut sim = Sim::with(
        Settings {
            control: Control::Host,
            ..Settings::default()
        },
        0,
    );
    for m in ["a", "b"] {
        sim.join(m);
        sim.advance(10);
        sim.ready(m);
    }
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    assert_eq!(states(&sim.seek("b", 1_000)), 1);
}

#[test]
fn only_the_host_ends_the_room() {
    let mut sim = host_room(Control::Host);
    for member in ["b", "c"] {
        let outs = sim.cmd(member, Command::End);
        assert!(matches!(
            outs.as_slice(),
            [Out::Error {
                code: "not_allowed",
                ..
            }]
        ));
        assert_ne!(sim.snap().phase, Phase::Ended);
    }
    // The acting host is a member of another user: refused too.
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    let outs = sim.cmd("b", Command::End);
    assert!(matches!(
        outs.as_slice(),
        [Out::Error {
            code: "not_allowed",
            ..
        }]
    ));
    assert_ne!(sim.snap().phase, Phase::Ended);
}

#[test]
fn the_host_ends_the_room_for_everyone() {
    let mut sim = host_room(Control::Everyone);
    let outs = sim.cmd("a", Command::End);
    assert!(outs.contains(&Out::Ended {
        reason: "host_ended"
    }));
    assert_eq!(sim.snap().phase, Phase::Ended);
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

    fn decide(&mut self, member: &str, choice: NextChoice) -> Vec<Out> {
        self.cmd(member, Command::NextDecision { choice })
    }
}

fn item_prompt(outs: &[Out]) -> Option<(Vec<String>, String)> {
    outs.iter().find_map(|o| match o {
        Out::SharePrompt {
            kind: "item",
            users,
            item_id,
        } => Some((
            users.iter().map(|u| u.user_id.clone()).collect(),
            item_id.clone(),
        )),
        _ => None,
    })
}

#[test]
fn create_without_an_item_is_idle() {
    let sim = Sim::idle_with(&[]);
    let snap = sim.snap();
    assert_eq!(snap.phase, Phase::Idle);
    assert_eq!(snap.item_id, None);
    assert_eq!(snap.file_id, None);
    assert_eq!(snap.position_ms, 0);
    assert_eq!(sim.room.next_wake(), None);
    let saved = sim.room.save(sim.now);
    assert_eq!(saved.phase, SavedPhase::Idle);
    assert_eq!(saved.item_id, None);
}

#[test]
fn an_idle_room_refuses_play_pause_seek_and_next_with_no_title() {
    let mut sim = Sim::idle_with(&["a", "b"]);
    let before = sim.snap();
    for (member, command) in [
        (
            "b",
            Command::Play {
                seen_rev: before.rev,
            },
        ),
        (
            "b",
            Command::Pause {
                seen_rev: before.rev,
                position_ms: None,
            },
        ),
        ("a", Command::Seek { position_ms: 5000 }),
        ("a", Command::NextNow),
        ("a", Command::CancelNext),
    ] {
        let outs = sim.cmd(member, command);
        assert!(has_error(&outs, "no_title"), "{outs:?}");
    }
    assert_eq!(sim.snap(), before);
}

#[test]
fn an_idle_room_still_takes_members_settings_invites_kicks_and_end() {
    let mut sim = Sim::idle_with(&["a", "b"]);
    assert_eq!(
        sim.room.join_decision("stranger", false, false),
        JoinDecision::Allow
    );
    sim.cmd(
        "a",
        Command::Invite {
            user_ids: vec!["x".into()],
        },
    );
    let outs = sim.set(
        "a",
        SettingsPatch {
            name: Some("Late show".into()),
            ..patch()
        },
    );
    assert!(!has_error(&outs, "invalid"));
    assert_eq!(sim.snap().settings.name, "Late show");
    sim.cmd("a", Command::Kick { member: "b".into() });
    assert!(sim.room.member("b").is_none());
    let outs = sim.cmd("a", Command::End);
    assert!(has_out(&outs, |o| matches!(o, Out::Ended { .. })));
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

#[test]
fn set_item_from_idle_waits_then_pauses_at_zero() {
    let mut sim = Sim::idle_with(&["a", "b"]);
    let rev = sim.rev();
    let outs = sim.set_item("a", next_item(&[], true));
    assert!(!has_error(&outs, "not_allowed"));
    let snap = sim.snap();
    assert_eq!(snap.item_id.as_deref(), Some("item2"));
    assert_eq!(snap.file_id.as_deref(), Some("file2"));
    assert_eq!(snap.position_ms, 0);
    assert!(matches!(snap.phase, Phase::Waiting { resume: false, .. }));
    assert_eq!(snap.changed_by.as_deref(), Some("a"));
    assert!(snap.rev > rev);
    // Joiners of the idle room take part in the gate.
    assert_eq!(snap.waiting_on, vec!["a".to_string(), "b".to_string()]);
    sim.ready("a");
    assert!(matches!(sim.snap().phase, Phase::Waiting { .. }));
    sim.ready("b");
    let snap = sim.snap();
    assert_eq!(snap.phase, Phase::Paused);
    assert_eq!(snap.position_ms, 0);
}

#[test]
fn set_item_mid_play_restarts_the_room_on_the_new_title() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let rev = sim.rev();
    sim.set_item("b-never", next_item(&[], true));
    assert_eq!(sim.rev(), rev, "an unknown sender changes nothing");
    sim.set_item("a", next_item(&[], true));
    let snap = sim.snap();
    assert_eq!(snap.item_id.as_deref(), Some("item2"));
    assert_eq!(snap.position_ms, 0);
    assert!(matches!(snap.phase, Phase::Waiting { resume: false, .. }));
    assert_eq!(snap.rev, rev + 1);
    assert_eq!(snap.changed_by.as_deref(), Some("a"));
    sim.ready("a");
    sim.ready("b");
    assert_eq!(sim.snap().phase, Phase::Paused);
}

#[test]
fn set_item_from_a_non_host_is_not_allowed() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    let before = sim.snap();
    let outs = sim.set_item("b", next_item(&[], true));
    assert!(has_error(&outs, "not_allowed"));
    assert_eq!(sim.snap(), before);
}

#[test]
fn the_acting_host_may_set_the_item_while_the_host_is_away() {
    let mut sim = host_room(Control::Host);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    let outs = sim.set_item("b", next_item(&[], true));
    assert!(!has_error(&outs, "not_allowed"));
    assert_eq!(sim.snap().item_id.as_deref(), Some("item2"));
    assert_eq!(sim.snap().changed_by.as_deref(), Some("b"));
    let outs = sim.set_item("c", next_item(&[], true));
    assert!(has_error(&outs, "not_allowed"));
}

#[test]
fn a_sender_without_own_access_to_the_new_item_is_not_allowed() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    let before = sim.snap();
    let outs = sim.set_item("a", next_item(&[], false));
    assert!(has_error(&outs, "not_allowed"));
    assert_eq!(sim.snap(), before);
}

#[test]
fn setting_the_same_item_and_file_changes_nothing() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    let before = sim.snap();
    let same = NextItem {
        item_id: "item".into(),
        file_id: "file".into(),
        duration_ms: DURATION,
        no_access: vec![],
        host_has_access: true,
    };
    let outs = sim.set_item("a", same.clone());
    assert!(outs.is_empty(), "{outs:?}");
    assert_eq!(sim.snap(), before);
    // The same item with another file is a change.
    sim.set_item(
        "a",
        NextItem {
            file_id: "other".into(),
            ..same
        },
    );
    assert_eq!(sim.snap().file_id.as_deref(), Some("other"));
}

#[test]
fn members_without_access_to_the_new_item_open_a_share_prompt_and_the_room_plays_on() {
    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    let before = sim.snap();
    let outs = sim.set_item("a", next_item(&["c"], true));
    assert_eq!(
        item_prompt(&outs),
        Some((vec!["c".to_string()], "item2".to_string()))
    );
    assert_eq!(sim.snap(), before, "title and phase stay while it is open");
    assert_eq!(states(&outs), 0);
    assert_eq!(
        sim.room.next_wake(),
        Some(Timestamp(sim.now.0 + ITEM_PROMPT))
    );
}

#[test]
fn sharing_the_new_item_gives_room_passes_and_changes_the_title() {
    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    sim.set_item("a", next_item(&["c"], true));
    // Only a host may answer.
    let outs = sim.decide("b", NextChoice::Share);
    assert!(has_error(&outs, "not_allowed"));
    sim.decide("a", NextChoice::Share);
    let snap = sim.snap();
    assert_eq!(snap.item_id.as_deref(), Some("item2"));
    assert!(matches!(snap.phase, Phase::Waiting { resume: false, .. }));
    assert_eq!(snap.changed_by.as_deref(), Some("a"));
    assert!(sim.room.has_pass("c"));
    assert!(sim.room.member("c").is_some());
    assert!(!sim.room.member("c").unwrap().own_access);
}

#[test]
fn changing_the_title_without_them_removes_those_users() {
    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    sim.set_item("a", next_item(&["c"], true));
    let outs = sim.decide("a", NextChoice::Without);
    assert!(has_out(&outs, |o| matches!(
        o,
        Out::Removed { user_id, reason: "no_access" } if user_id == "c"
    )));
    assert!(sim.room.member("c").is_none());
    assert!(!sim.room.has_pass("c"));
    assert_eq!(sim.snap().item_id.as_deref(), Some("item2"));
    assert_eq!(sim.snap().changed_by.as_deref(), Some("a"));
}

#[test]
fn stopping_cancels_the_title_change() {
    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    let before = sim.snap();
    sim.set_item("a", next_item(&["c"], true));
    let outs = sim.decide("a", NextChoice::Stop);
    assert!(outs.is_empty());
    assert_eq!(sim.snap(), before);
    assert!(sim.room.member("c").is_some());
    assert_eq!(sim.room.pending_item_id(), None);
    // A late answer does nothing.
    sim.decide("a", NextChoice::Share);
    assert_eq!(sim.snap(), before);
}

#[test]
fn no_answer_to_the_item_prompt_in_sixty_seconds_counts_as_stop() {
    let mut sim = Sim::paused_with(&["a", "b", "c"]);
    let before = sim.snap();
    sim.set_item("a", next_item(&["c"], true));
    assert_eq!(sim.room.pending_item_id(), Some("item2"));
    sim.advance(ITEM_PROMPT - 1);
    sim.event(Event::Tick);
    assert_eq!(sim.room.pending_item_id(), Some("item2"));
    sim.advance(1);
    sim.event(Event::Tick);
    assert_eq!(sim.room.pending_item_id(), None);
    assert_eq!(sim.snap(), before);
    sim.decide("a", NextChoice::Share);
    assert_eq!(sim.snap(), before);
}

#[test]
fn set_item_from_ended_cancels_up_next() {
    let mut sim = Sim::ended_with(&["a", "b"]);
    sim.candidate(next_item(&[], true));
    assert!(sim.snap().up_next.is_some());
    sim.set_item(
        "a",
        NextItem {
            item_id: "item3".into(),
            file_id: "file3".into(),
            ..next_item(&[], true)
        },
    );
    let snap = sim.snap();
    assert_eq!(snap.up_next, None);
    assert_eq!(snap.item_id.as_deref(), Some("item3"));
    assert_eq!(snap.position_ms, 0);
    assert!(matches!(snap.phase, Phase::Waiting { resume: false, .. }));
    // The old countdown does not fire.
    sim.advance(UP_NEXT * 2);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().item_id.as_deref(), Some("item3"));
}

#[test]
fn changing_the_title_ends_the_old_room_passes() {
    let mut sim = Sim::paused_with(&["a", "b", "c"]);
    sim.cmd(
        "a",
        Command::Share {
            user_ids: vec!["c".into()],
        },
    );
    assert!(sim.room.has_pass("c"));
    sim.set_item("a", next_item(&[], true));
    assert!(!sim.room.has_pass("c"));
}

#[test]
fn a_saved_idle_room_comes_back_idle_and_a_titled_room_as_before() {
    let sim = Sim::idle_with(&["a"]);
    let saved = sim.room.save(sim.now);
    let (room, ended) = Room::restore(saved, sim.now);
    assert!(!ended);
    assert_eq!(room.snapshot().phase, Phase::Idle);
    assert_eq!(room.snapshot().item_id, None);
    let sim = Sim::paused_with(&["a"]);
    let (room, _) = Room::restore(sim.room.save(sim.now), sim.now);
    assert_eq!(room.snapshot().phase, Phase::Paused);
    assert_eq!(room.snapshot().item_id.as_deref(), Some("item"));
}

// ---- clear_item, here and away (2026-11-23) ----

fn join_prompt(outs: &[Out]) -> Option<Vec<MemberId>> {
    outs.iter().find_map(|o| match o {
        Out::JoinPrompt { members } => Some(members.clone()),
        _ => None,
    })
}

#[test]
fn clear_item_from_the_host_makes_the_room_idle_with_no_title() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.room.member("b").expect("b");
    let before = sim.snap();
    let outs = sim.cmd("a", Command::ClearItem);
    assert!(!outs.iter().any(|o| matches!(o, Out::Error { .. })));
    assert_eq!(states(&outs), 1);
    let snap = sim.snap();
    assert_eq!(snap.phase, Phase::Idle);
    assert_eq!(snap.item_id, None);
    assert_eq!(snap.file_id, None);
    assert_eq!(snap.position_ms, 0);
    assert!(snap.rev > before.rev);
    assert_eq!(snap.changed_by.as_deref(), Some("a"));
    assert_eq!(snap.settings, before.settings, "settings stay");
    assert_eq!(sim.room.member_views().len(), 2, "members stay");
    assert!(snap.waiting_on.is_empty());
    assert_eq!(sim.room.next_wake(), None, "no item end, no gate");
    // Idle already: nothing changes and nothing is refused.
    let rev = sim.rev();
    assert_eq!(sim.cmd("a", Command::ClearItem), Vec::new());
    assert_eq!(sim.rev(), rev);
}

#[test]
fn clear_item_ends_gates_catch_up_and_join_prompts() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.join("c");
    assert_eq!(sim.room.member("c").unwrap().gate, Gate::Joining);
    sim.room.members.get_mut("b").unwrap().gate = Gate::CatchUp;
    let outs = sim.cmd("a", Command::ClearItem);
    assert_eq!(join_prompt(&outs), Some(Vec::new()), "the prompt closes");
    for id in ["a", "b", "c"] {
        assert_eq!(sim.room.member(id).unwrap().gate, Gate::Normal, "{id}");
        assert!(sim.room.member(id).unwrap().watching, "{id} still watching");
    }
    // The host can pick another title right away.
    sim.set_item("a", next_item(&[], true));
    assert_eq!(sim.snap().item_id.as_deref(), Some("item2"));
    assert_eq!(
        sim.snap().waiting_on,
        vec!["a".to_string(), "b".to_string(), "c".to_string()]
    );
}

#[test]
fn clear_item_from_the_acting_host_works() {
    let mut sim = host_room(Control::Host);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
    let outs = sim.cmd("b", Command::ClearItem);
    assert!(!has_error(&outs, "not_allowed"));
    assert_eq!(sim.snap().phase, Phase::Idle);
    assert_eq!(sim.snap().changed_by.as_deref(), Some("b"));
}

#[test]
fn clear_item_from_a_plain_member_is_refused() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    let before = sim.snap();
    let outs = sim.cmd("b", Command::ClearItem);
    assert!(has_error(&outs, "not_allowed"));
    assert_eq!(sim.snap(), before);
    // Also with `control = everyone` and in an idle room.
    let mut idle = Sim::idle_with(&["a", "b"]);
    assert!(has_error(&idle.cmd("b", Command::ClearItem), "not_allowed"));
}

#[test]
fn clear_item_cancels_a_pending_item_share_prompt() {
    let mut sim = Sim::playing_with(&["a", "b", "c"]);
    sim.set_item("a", next_item(&["c"], true));
    assert_eq!(sim.room.pending_item_id(), Some("item2"));
    sim.cmd("a", Command::ClearItem);
    assert_eq!(sim.room.pending_item_id(), None);
    assert_eq!(sim.room.next_wake(), None, "no prompt timer left");
    // A late answer changes nothing.
    sim.decide("a", NextChoice::Share);
    assert_eq!(sim.snap().phase, Phase::Idle);
    assert!(!sim.room.has_pass("c"));
}

#[test]
fn clear_item_cancels_up_next_and_lets_join_requests_in() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.seek("a", DURATION);
    sim.event(Event::NextCandidate(Some(next_item(&["b"], true))));
    assert!(sim.snap().up_next.is_some());
    sim.event(Event::JoinRequest {
        user_id: "u-x".into(),
        name: "X".into(),
    });
    let outs = sim.cmd("a", Command::ClearItem);
    assert_eq!(sim.snap().up_next, None);
    assert!(outs.contains(&Out::JoinApproved {
        user_id: "u-x".into()
    }));
    // The next-episode question is gone too.
    sim.decide("a", NextChoice::Share);
    assert_eq!(sim.snap().phase, Phase::Idle);
}

#[test]
fn a_device_not_watching_never_blocks_a_seek_or_play_gate() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.join_only("b");
    sim.seek("a", 5_000);
    assert_eq!(sim.snap().waiting_on, vec!["a".to_string()]);
    // Its ready is ignored; it never joins the gate.
    sim.ready("b");
    assert_eq!(sim.snap().waiting_on, vec!["a".to_string()]);
    sim.ready("a");
    assert_eq!(sim.snap().phase, Phase::Paused);
    sim.play("a");
    assert_eq!(sim.snap().phase, Phase::Playing, "no wait for b");
    // At a gate deadline it is not moved to CatchUp, and its stalls count for nothing.
    sim.cmd("b", Command::Buffering { position_ms: 0 });
    sim.advance(STALL_GRACE + 1);
    sim.event(Event::Tick);
    assert_eq!(sim.snap().phase, Phase::Playing);
    sim.seek("a", 9_000);
    sim.advance(10_000);
    sim.event(Event::Tick);
    assert_ne!(sim.room.member("b").unwrap().gate, Gate::CatchUp);
}

#[test]
fn away_during_a_gate_releases_it() {
    let mut sim = Sim::paused_with(&["a", "b"]);
    sim.seek("a", 5_000);
    sim.ready("a");
    assert_eq!(sim.snap().waiting_on, vec!["b".to_string()]);
    let outs = sim.cmd("b", Command::Away);
    assert_eq!(states(&outs), 1);
    assert_eq!(sim.snap().phase, Phase::Paused, "nothing waits for b");
    assert!(!sim.room.member_views()[1].watching);
}

#[test]
fn here_while_a_title_plays_joins_late() {
    let mut sim = Sim::playing_with(&["a"]);
    let outs = sim.join_only("b");
    assert_eq!(join_prompt(&outs), None, "no prompt before here");
    // Not watching: in_sync is ignored.
    let at = sim.now;
    let pos = sim.room.position_at(at);
    sim.cmd(
        "b",
        Command::InSync {
            position_ms: pos,
            at,
        },
    );
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Joining);

    let outs = sim.cmd("b", Command::Here);
    assert_eq!(join_prompt(&outs), Some(vec!["b".to_string()]));
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Joining);
    assert_eq!(sim.snap().phase, Phase::Playing, "the room plays on");
    sim.advance(3_000);
    let at = sim.now;
    let pos = sim.room.position_at(at);
    sim.cmd(
        "b",
        Command::InSync {
            position_ms: pos,
            at,
        },
    );
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Normal);
}

#[test]
fn here_in_an_idle_room_only_sets_the_flag() {
    let mut sim = Sim::idle_with(&[]);
    sim.join_only("a");
    let outs = sim.cmd("a", Command::Here);
    assert_eq!(states(&outs), 0);
    assert_eq!(members_outs(&outs), 1);
    assert!(sim.room.member_views()[0].watching);
    assert_eq!(sim.room.member("a").unwrap().gate, Gate::Normal);
}

#[test]
fn a_quick_reconnect_of_a_watching_device_is_silent() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.drop_member("b");
    sim.advance(5_000);
    sim.join_only("b");
    assert!(
        !sim.room.member("b").unwrap().watching,
        "reconnect starts not watching"
    );
    let outs = sim.cmd("b", Command::Here);
    assert_eq!(join_prompt(&outs), None);
    assert_eq!(sim.room.member("b").unwrap().gate, Gate::Joining);
}

#[test]
fn the_last_watching_device_going_away_pauses_a_playing_room() {
    let mut sim = Sim::playing_with(&["a", "b"]);
    sim.cmd("a", Command::Away);
    assert_eq!(sim.snap().phase, Phase::Playing, "b still watches");
    sim.advance(1_000);
    let pos = sim.room.position_at(sim.now);
    sim.cmd("b", Command::Away);
    let snap = sim.snap();
    assert_eq!(snap.phase, Phase::Paused);
    assert_eq!(snap.position_ms, pos);
    assert_eq!(snap.changed_by, None, "the room paused on its own");
    // Members stay; the host is connected and keeps the role.
    assert_eq!(sim.room.member_views().len(), 2);
    assert_eq!(sim.acting(), None);
}

#[test]
fn the_last_watching_device_disconnecting_pauses_a_playing_room() {
    let mut sim = Sim::playing_with(&["a"]);
    sim.join_only("b");
    sim.advance(1_000);
    let pos = sim.room.position_at(sim.now);
    sim.drop_member("a");
    assert_eq!(sim.snap().phase, Phase::Paused);
    assert_eq!(sim.snap().position_ms, pos);
}

#[test]
fn an_idle_room_with_the_host_not_watching_does_not_hand_off() {
    let mut sim = Sim::idle_with(&[]);
    sim.join_only("a");
    sim.join_only("b");
    sim.advance(60_000);
    sim.event(Event::Tick);
    assert_eq!(sim.acting(), None);
    assert_eq!(sim.room.next_wake(), None);
    // Disconnecting is what hands off.
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("b"));
}

#[test]
fn the_acting_host_is_a_watching_member_first() {
    let mut sim = host_room(Control::Host);
    // b joined before c, but only c watches.
    sim.cmd("b", Command::Away);
    sim.drop_member("a");
    sim.advance(HANDOFF_DELAY);
    sim.event(Event::Tick);
    assert_eq!(sim.acting().as_deref(), Some("c"));
}

#[test]
fn the_members_list_carries_watching() {
    let mut sim = Sim::paused_with(&["a"]);
    sim.join_only("b");
    let views = sim.room.member_views();
    assert!(views[0].watching && !views[1].watching);
    sim.cmd("b", Command::Here);
    assert!(sim.room.member_views()[1].watching);
    sim.drop_member("b");
    assert!(
        !sim.room.member_views()[1].watching,
        "offline is not watching"
    );
}
