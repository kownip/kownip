//! The room state machine. Pure: every rule takes `now` and returns the
//! outputs to broadcast. A later actor owns the clock, sends `Event::Tick` at
//! or after [`Room::next_wake`], and fans the outputs out.

use std::collections::BTreeMap;

use crate::timestamp::{Duration, Timestamp, MILLISECOND, SECOND};

/// A member's connection id within a room.
pub type MemberId = String;
/// An account id.
pub type UserId = String;

/// How close (ms) a member's reported position must be to the room's.
pub const READY_TOLERANCE_MS: i64 = 500;
/// The smallest start lead when the room begins playing, in ms.
pub const MIN_LEAD: i64 = 300;
/// The largest start lead when the room begins playing, in ms.
pub const MAX_LEAD: i64 = 1500;
/// Seeks closer together than this (ms) merge into one wait.
pub const SEEK_DEBOUNCE: i64 = 250;
/// A play/pause that reverses the previous one within this (ms) may be dropped.
pub const TOGGLE_DEBOUNCE: i64 = 1500;

/// Who may send play, pause and seek.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Every member.
    Everyone,
    /// The host (or the acting host) only.
    Host,
}

/// What a long stall does to the room. Stored only in this step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallPolicy {
    /// Pause the room once, then the member catches up alone.
    PauseOnce,
    /// Never pause the room.
    Never,
    /// Wait for every long stall.
    Always,
}

/// Who can find and join the room. Stored only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Listed with its title.
    Open,
    /// Listed without its title.
    Closed,
    /// Listed only to invited users.
    Hidden,
}

/// Room settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The room name.
    pub name: String,
    /// Who may control playback.
    pub control: Control,
    /// Stall handling.
    pub stall_policy: StallPolicy,
    /// Move to the next episode together.
    pub auto_next: bool,
    /// Visibility.
    pub access: Access,
    /// Member cap.
    pub max_members: u8,
    /// How long the gate waits for members who are not ready.
    pub gate_timeout: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            name: String::new(),
            control: Control::Everyone,
            stall_policy: StallPolicy::PauseOnce,
            auto_next: true,
            access: Access::Open,
            max_members: 8,
            gate_timeout: Duration(5 * SECOND.0),
        }
    }
}

/// The room's playback phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Stopped at `position_ms`.
    Paused,
    /// Playing from `position_ms` at `anchor`.
    Playing,
    /// Waiting for members to be ready at `position_ms`.
    Waiting {
        /// Start playing once the gate passes.
        resume: bool,
        /// When the gate passes regardless.
        deadline: Timestamp,
    },
    /// The item finished.
    Ended,
}

/// A member's connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conn {
    /// Connected.
    Connected,
    /// Disconnected since the given time.
    Away {
        /// When the member went away.
        since: Timestamp,
    },
}

/// Whether a member holds the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Counted by the gate.
    Normal,
    /// Still loading; not counted.
    Joining,
    /// Too slow; catches up alone, not counted.
    CatchUp,
}

/// What a member's player can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// Can adjust playback rate.
    pub rate: bool,
}

/// A room member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Connection id.
    pub id: MemberId,
    /// Account id.
    pub user_id: UserId,
    /// Display name.
    pub name: String,
    /// Player capabilities.
    pub caps: Caps,
    /// Connection state.
    pub conn: Conn,
    /// Last round-trip time.
    pub rtt: Duration,
    /// Gate state.
    pub gate: Gate,
    /// The rev this member last reported ready at.
    pub ready_rev: Option<u64>,
    /// When the member joined.
    pub joined_at: Timestamp,
    /// The member can access the item through their own library grants
    /// (not a room pass).
    pub own_access: bool,
    /// When the member's current stall started.
    pub stalled_since: Option<Timestamp>,
}

/// A member as listed to the room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberView {
    /// Connection id.
    pub id: MemberId,
    /// Account id.
    pub user_id: UserId,
    /// Display name.
    pub name: String,
    /// Whether a device is connected.
    pub connected: bool,
    /// Gate state.
    pub gate: Gate,
    /// Whether the member is stalled now.
    pub stalled: bool,
    /// Whether the member has their own access to the item.
    pub own_access: bool,
}

/// What a room starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomInit {
    /// Room id.
    pub id: String,
    /// Join code.
    pub code: String,
    /// The host's account id.
    pub host: UserId,
    /// The item being watched.
    pub item_id: String,
    /// The file being played.
    pub file_id: String,
    /// The item length in ms.
    pub duration_ms: i64,
    /// Where to start in ms.
    pub start_ms: i64,
    /// Settings.
    pub settings: Settings,
}

/// A member's playback command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Start playing.
    Play {
        /// The rev the sender last saw.
        seen_rev: u64,
    },
    /// Stop playing.
    Pause {
        /// The rev the sender last saw.
        seen_rev: u64,
        /// The sender's position; unused for now.
        position_ms: Option<i64>,
    },
    /// Jump to a position.
    Seek {
        /// The target in ms.
        position_ms: i64,
    },
    /// The sender is settled at a position.
    Ready {
        /// The rev the sender is ready for.
        rev: u64,
        /// The sender's position in ms.
        position_ms: i64,
    },
}

/// An input to the room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A member joins or reconnects.
    Join {
        /// Connection id.
        member: MemberId,
        /// Account id.
        user_id: UserId,
        /// Display name.
        name: String,
        /// Player capabilities.
        caps: Caps,
        /// The member can access the item through their own grants.
        own_access: bool,
    },
    /// A member's connection dropped.
    Disconnect {
        /// Connection id.
        member: MemberId,
    },
    /// A round-trip measurement.
    Rtt {
        /// Connection id.
        member: MemberId,
        /// The measured time.
        rtt: Duration,
    },
    /// A playback command.
    Command {
        /// Sender.
        member: MemberId,
        /// The command.
        command: Command,
    },
    /// Time passed; see [`Room::next_wake`].
    Tick,
}

/// The room state as members see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// State revision.
    pub rev: u64,
    /// Room name.
    pub name: String,
    /// The item.
    pub item_id: String,
    /// The file.
    pub file_id: String,
    /// The phase.
    pub phase: Phase,
    /// Position in ms at `anchor` (or the held position).
    pub position_ms: i64,
    /// The time `position_ms` applies to.
    pub anchor: Timestamp,
    /// Settings.
    pub settings: Settings,
    /// The host's account id.
    pub host: UserId,
    /// A member acting as host.
    pub acting_host: Option<MemberId>,
    /// Gate members not yet ready, sorted by id. Empty outside Waiting.
    pub waiting_on: Vec<MemberId>,
}

/// An output of the room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// Broadcast a new state.
    State(Snapshot),
    /// Broadcast the member list.
    Members(Vec<MemberView>),
    /// Send the current state to one member only.
    Resync {
        /// Recipient.
        member: MemberId,
    },
    /// Reject a command.
    Error {
        /// Recipient.
        member: MemberId,
        /// Machine-readable code.
        code: &'static str,
    },
}

/// The last applied play/pause change.
#[derive(Debug, Clone)]
struct Toggle {
    at: Timestamp,
    member: MemberId,
    rev_after: u64,
    play: bool,
}

/// One room.
#[derive(Debug, Clone)]
pub struct Room {
    #[allow(dead_code)]
    id: String,
    #[allow(dead_code)]
    code: String,
    host: UserId,
    item_id: String,
    file_id: String,
    duration_ms: i64,
    settings: Settings,
    phase: Phase,
    position_ms: i64,
    anchor: Timestamp,
    rev: u64,
    members: BTreeMap<MemberId, Member>,
    acting_host: Option<MemberId>,
    last_toggle: Option<Toggle>,
    /// When the seek that created the current Waiting was applied.
    last_seek: Option<Timestamp>,
}

fn ms(d: Duration) -> i64 {
    d.0 / MILLISECOND.0
}

impl Room {
    /// A new room, waiting for its first member.
    pub fn new(now: Timestamp, init: RoomInit) -> Room {
        let deadline = Timestamp(now.0 + ms(init.settings.gate_timeout));
        Room {
            id: init.id,
            code: init.code,
            host: init.host,
            item_id: init.item_id,
            file_id: init.file_id,
            duration_ms: init.duration_ms,
            position_ms: init.start_ms.clamp(0, init.duration_ms.max(0)),
            settings: init.settings,
            phase: Phase::Waiting {
                resume: false,
                deadline,
            },
            anchor: now,
            rev: 1,
            members: BTreeMap::new(),
            acting_host: None,
            last_toggle: None,
            last_seek: None,
        }
    }

    /// Applies one event and returns what to send: any direct replies, then
    /// `State` when the snapshot changed, then `Members` when the member
    /// list changed.
    pub fn handle(&mut self, now: Timestamp, event: Event) -> Vec<Out> {
        let before = self.snapshot();
        let before_members = self.member_views();
        let mut outs = self.apply(now, event);
        let after = self.snapshot();
        if after != before {
            outs.push(Out::State(after));
        }
        let members = self.member_views();
        if members != before_members {
            outs.push(Out::Members(members));
        }
        outs
    }

    fn apply(&mut self, now: Timestamp, event: Event) -> Vec<Out> {
        match event {
            Event::Join {
                member,
                user_id,
                name,
                caps,
                own_access,
            } => self.join(now, member, user_id, name, caps, own_access),
            Event::Disconnect { member } => self.disconnect(now, &member),
            Event::Rtt { member, rtt } => {
                if let Some(m) = self.members.get_mut(&member) {
                    m.rtt = rtt;
                }
                Vec::new()
            }
            Event::Command { member, command } => {
                if !self.members.contains_key(&member) {
                    return Vec::new();
                }
                match command {
                    Command::Ready { rev, position_ms } => {
                        self.ready(now, &member, rev, position_ms)
                    }
                    Command::Play { seen_rev } => {
                        self.controlled(&member, |r| r.play(now, &member, seen_rev))
                    }
                    Command::Pause { seen_rev, .. } => {
                        self.controlled(&member, |r| r.pause(now, &member, seen_rev))
                    }
                    Command::Seek { position_ms } => {
                        self.controlled(&member, |r| r.seek(now, position_ms))
                    }
                }
            }
            Event::Tick => self.tick(now),
        }
    }

    /// The current state.
    pub fn snapshot(&self) -> Snapshot {
        let waiting_on = if matches!(self.phase, Phase::Waiting { .. }) {
            self.gate_members()
                .filter(|m| m.ready_rev != Some(self.rev))
                .map(|m| m.id.clone())
                .collect()
        } else {
            Vec::new()
        };
        Snapshot {
            rev: self.rev,
            name: self.settings.name.clone(),
            item_id: self.item_id.clone(),
            file_id: self.file_id.clone(),
            phase: self.phase,
            position_ms: self.position_ms,
            anchor: self.anchor,
            settings: self.settings.clone(),
            host: self.host.clone(),
            acting_host: self.acting_host.clone(),
            waiting_on,
        }
    }

    /// The media position at `t`.
    pub fn position_at(&self, t: Timestamp) -> i64 {
        if self.phase == Phase::Playing && t >= self.anchor {
            (self.position_ms + (t.0 - self.anchor.0)).clamp(0, self.duration_ms.max(0))
        } else {
            self.position_ms
        }
    }

    /// When the actor should next send `Tick`: the gate deadline.
    pub fn next_wake(&self) -> Option<Timestamp> {
        match self.phase {
            Phase::Waiting { deadline, .. } => Some(deadline),
            _ => None,
        }
    }

    /// The members, by join order.
    pub fn member_views(&self) -> Vec<MemberView> {
        let mut list: Vec<&Member> = self.members.values().collect();
        list.sort_by(|a, b| (a.joined_at.0, &a.id).cmp(&(b.joined_at.0, &b.id)));
        list.into_iter()
            .map(|m| MemberView {
                id: m.id.clone(),
                user_id: m.user_id.clone(),
                name: m.name.clone(),
                connected: m.conn == Conn::Connected,
                gate: m.gate,
                stalled: m.stalled_since.is_some(),
                own_access: m.own_access,
            })
            .collect()
    }

    /// A member by id.
    pub fn member(&self, id: &str) -> Option<&Member> {
        self.members.get(id)
    }

    // ---- helpers ----

    fn gate_members(&self) -> impl Iterator<Item = &Member> {
        self.members
            .values()
            .filter(|m| m.conn == Conn::Connected && m.gate == Gate::Normal)
    }

    fn gate_satisfied(&self) -> bool {
        self.gate_members().all(|m| m.ready_rev == Some(self.rev))
    }

    fn lead_ms(&self) -> i64 {
        let max = self.gate_members().map(|m| ms(m.rtt)).max().unwrap_or(0);
        max.clamp(MIN_LEAD, MAX_LEAD)
    }

    fn gate_timeout_ms(&self) -> i64 {
        ms(self.settings.gate_timeout)
    }

    /// Bumps the rev. Ready members stay ready (at the new rev) when
    /// `keep_ready`, otherwise every ready flag is cleared.
    fn bump(&mut self, keep_ready: bool) {
        let old = self.rev;
        self.rev += 1;
        for m in self.members.values_mut() {
            m.ready_rev = if keep_ready && m.ready_rev == Some(old) {
                Some(self.rev)
            } else {
                None
            };
        }
    }

    /// Leaves Waiting: plays (with a lead) when `resume`, else pauses.
    fn start_or_hold(&mut self, now: Timestamp, resume: bool) {
        if resume {
            self.phase = Phase::Playing;
            self.anchor = Timestamp(now.0 + self.lead_ms());
        } else {
            self.phase = Phase::Paused;
            self.anchor = now;
        }
        self.last_seek = None;
        self.bump(true);
    }

    fn pass_gate(&mut self, now: Timestamp) {
        if let Phase::Waiting { resume, .. } = self.phase {
            self.start_or_hold(now, resume);
        }
    }

    fn is_host(&self, member: &str) -> bool {
        self.acting_host.as_deref() == Some(member)
            || self
                .members
                .get(member)
                .is_some_and(|m| m.user_id == self.host)
    }

    fn controlled(&mut self, member: &str, f: impl FnOnce(&mut Room) -> Vec<Out>) -> Vec<Out> {
        if self.settings.control == Control::Host && !self.is_host(member) {
            return vec![Out::Error {
                member: member.to_string(),
                code: "not_allowed",
            }];
        }
        f(self)
    }

    fn debounced(&self, now: Timestamp, member: &str, seen_rev: u64, play: bool) -> bool {
        match &self.last_toggle {
            Some(t) if t.play != play && now.0 - t.at.0 < TOGGLE_DEBOUNCE => {
                t.member != member || seen_rev < t.rev_after
            }
            _ => false,
        }
    }

    fn record_toggle(&mut self, now: Timestamp, member: &str, play: bool) {
        self.last_toggle = Some(Toggle {
            at: now,
            member: member.to_string(),
            rev_after: self.rev,
            play,
        });
    }

    // ---- rules ----

    fn join(
        &mut self,
        now: Timestamp,
        id: MemberId,
        user_id: UserId,
        name: String,
        caps: Caps,
        own_access: bool,
    ) -> Vec<Out> {
        match self.members.get_mut(&id) {
            Some(m) => {
                m.conn = Conn::Connected;
                m.gate = Gate::Joining;
                m.ready_rev = None;
                m.name = name;
                m.caps = caps;
                m.own_access = own_access;
                m.stalled_since = None;
            }
            None => {
                self.members.insert(
                    id.clone(),
                    Member {
                        id,
                        user_id,
                        name,
                        caps,
                        conn: Conn::Connected,
                        rtt: Duration::ZERO,
                        gate: Gate::Joining,
                        ready_rev: None,
                        joined_at: now,
                        own_access,
                        stalled_since: None,
                    },
                );
            }
        }
        Vec::new()
    }

    fn disconnect(&mut self, now: Timestamp, id: &str) -> Vec<Out> {
        match self.members.get_mut(id) {
            Some(m) if m.conn == Conn::Connected => m.conn = Conn::Away { since: now },
            _ => return Vec::new(),
        }
        if matches!(self.phase, Phase::Waiting { .. }) && self.gate_satisfied() {
            self.pass_gate(now);
        }
        Vec::new()
    }

    fn ready(&mut self, now: Timestamp, id: &str, rev: u64, position_ms: i64) -> Vec<Out> {
        if rev != self.rev
            || (position_ms - self.position_ms).abs() > READY_TOLERANCE_MS
            || matches!(self.phase, Phase::Playing | Phase::Ended)
        {
            return Vec::new();
        }
        let current = self.rev;
        let Some(m) = self.members.get_mut(id) else {
            return Vec::new();
        };
        m.ready_rev = Some(current);
        if m.gate == Gate::Joining {
            m.gate = Gate::Normal;
        }
        // A smaller waiting_on alone does not bump the rev, so in-flight
        // Readys stay valid.
        if matches!(self.phase, Phase::Waiting { .. }) && self.gate_satisfied() {
            self.pass_gate(now);
        }
        Vec::new()
    }

    fn tick(&mut self, now: Timestamp) -> Vec<Out> {
        let Phase::Waiting { deadline, .. } = self.phase else {
            return Vec::new();
        };
        if now < deadline {
            return Vec::new();
        }
        let rev = self.rev;
        for m in self.members.values_mut() {
            if m.conn == Conn::Connected && m.gate == Gate::Normal && m.ready_rev != Some(rev) {
                m.gate = Gate::CatchUp;
            }
        }
        self.pass_gate(now);
        Vec::new()
    }

    fn play(&mut self, now: Timestamp, member: &str, seen_rev: u64) -> Vec<Out> {
        let timeout = self.gate_timeout_ms();
        match self.phase {
            Phase::Playing | Phase::Ended | Phase::Waiting { resume: true, .. } => {
                return Vec::new()
            }
            _ => {}
        }
        if self.debounced(now, member, seen_rev, true) {
            return vec![Out::Resync {
                member: member.to_string(),
            }];
        }
        match self.phase {
            Phase::Waiting {
                resume: false,
                deadline,
            } => {
                self.phase = Phase::Waiting {
                    resume: true,
                    deadline,
                };
                if self.gate_satisfied() {
                    self.pass_gate(now);
                } else {
                    self.bump(true);
                }
            }
            Phase::Paused => {
                if self.gate_satisfied() {
                    self.start_or_hold(now, true);
                } else {
                    self.phase = Phase::Waiting {
                        resume: true,
                        deadline: Timestamp(now.0 + timeout),
                    };
                    self.last_seek = None;
                    self.bump(true);
                }
            }
            _ => return Vec::new(),
        }
        self.record_toggle(now, member, true);
        Vec::new()
    }

    fn pause(&mut self, now: Timestamp, member: &str, seen_rev: u64) -> Vec<Out> {
        match self.phase {
            Phase::Paused | Phase::Ended | Phase::Waiting { resume: false, .. } => {
                return Vec::new()
            }
            _ => {}
        }
        if self.debounced(now, member, seen_rev, false) {
            return vec![Out::Resync {
                member: member.to_string(),
            }];
        }
        match self.phase {
            Phase::Playing => {
                self.position_ms = self.position_at(now);
                self.phase = Phase::Paused;
                self.anchor = now;
                self.last_seek = None;
                self.bump(false);
            }
            Phase::Waiting { deadline, .. } => {
                self.phase = Phase::Waiting {
                    resume: false,
                    deadline,
                };
                self.bump(true);
            }
            _ => return Vec::new(),
        }
        self.record_toggle(now, member, false);
        Vec::new()
    }

    fn seek(&mut self, now: Timestamp, position_ms: i64) -> Vec<Out> {
        if self.phase == Phase::Ended {
            return Vec::new();
        }
        let target = position_ms.clamp(0, self.duration_ms.max(0));
        let merge = matches!(self.phase, Phase::Waiting { .. })
            && self
                .last_seek
                .is_some_and(|at| now.0 - at.0 < SEEK_DEBOUNCE);
        if !merge {
            let resume = matches!(
                self.phase,
                Phase::Playing | Phase::Waiting { resume: true, .. }
            );
            self.phase = Phase::Waiting {
                resume,
                deadline: Timestamp(now.0 + self.gate_timeout_ms()),
            };
            self.last_seek = Some(now);
        }
        self.position_ms = target;
        self.anchor = now;
        self.bump(false);
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
