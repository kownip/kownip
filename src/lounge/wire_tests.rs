use serde_json::{json, Value};

use super::*;
use crate::lounge::room::{NamedUser, Settings, UpNextView};
use crate::timestamp::Timestamp;

fn parse(v: Value) -> ClientMsg {
    ClientMsg::parse(&v.to_string()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

fn command(v: Value) -> Command {
    parse(v).into_command().expect("a command")
}

#[test]
fn hello_and_ping_have_no_command() {
    let hello = parse(json!({"t":"hello","device_id":"d1","caps":{"rate":true},"engine":"hls.js"}));
    assert_eq!(
        hello,
        ClientMsg::Hello {
            device_id: "d1".into(),
            caps: CapsIn { rate: true },
            engine: "hls.js".into()
        }
    );
    assert_eq!(hello.into_command(), None);
    let ping = parse(json!({"t":"ping","c0":12.5}));
    assert_eq!(ping.clone(), ClientMsg::Ping { c0: json!(12.5) });
    assert_eq!(ping.into_command(), None);
    assert_eq!(
        parse(json!({"t":"report","position_ms":1,"at":2})).into_command(),
        Some(Command::Report {
            position_ms: 1,
            at: Timestamp(2)
        })
    );
}

#[test]
fn every_client_message_maps_to_its_command() {
    let cases: Vec<(Value, Command)> = vec![
        (
            json!({"t":"play","seen_rev":3}),
            Command::Play { seen_rev: 3 },
        ),
        (
            json!({"t":"pause","seen_rev":3}),
            Command::Pause {
                seen_rev: 3,
                position_ms: None,
            },
        ),
        (
            json!({"t":"seek","position_ms":900}),
            Command::Seek { position_ms: 900 },
        ),
        (
            json!({"t":"ready","rev":4,"position_ms":10}),
            Command::Ready {
                rev: 4,
                position_ms: 10,
            },
        ),
        (
            json!({"t":"buffering","position_ms":5}),
            Command::Buffering { position_ms: 5 },
        ),
        (
            json!({"t":"buffered","position_ms":6}),
            Command::Buffered { position_ms: 6 },
        ),
        (
            json!({"t":"in_sync","position_ms":7,"at":8}),
            Command::InSync {
                position_ms: 7,
                at: Timestamp(8),
            },
        ),
        (json!({"t":"restarting"}), Command::Restarting),
        (
            json!({"t":"cant_play","reason":"codec"}),
            Command::CantPlay {
                reason: "codec".into(),
            },
        ),
        (json!({"t":"rejoin_gate"}), Command::RejoinGate),
        (
            json!({"t":"wait_for","member":"u:d"}),
            Command::WaitFor {
                member: "u:d".into(),
            },
        ),
        (json!({"t":"resume_now"}), Command::ResumeNow),
        (json!({"t":"next_now"}), Command::NextNow),
        (json!({"t":"cancel_next"}), Command::CancelNext),
        (
            json!({"t":"next_decision","choice":"share"}),
            Command::NextDecision {
                choice: NextChoice::Share,
            },
        ),
        (
            json!({"t":"next_decision","choice":"without"}),
            Command::NextDecision {
                choice: NextChoice::Without,
            },
        ),
        (
            json!({"t":"next_decision","choice":"stop"}),
            Command::NextDecision {
                choice: NextChoice::Stop,
            },
        ),
        (
            json!({"t":"share","user_ids":["a","b"]}),
            Command::Share {
                user_ids: vec!["a".into(), "b".into()],
            },
        ),
        (
            json!({"t":"share_decision","user_id":"a","allow":true}),
            Command::ShareDecision {
                user_id: "a".into(),
                allow: true,
            },
        ),
        (
            json!({"t":"invite","user_ids":["a"]}),
            Command::Invite {
                user_ids: vec!["a".into()],
            },
        ),
        (
            json!({"t":"uninvite","user_id":"a"}),
            Command::Uninvite {
                user_id: "a".into(),
            },
        ),
        (
            json!({"t":"kick","member":"m"}),
            Command::Kick { member: "m".into() },
        ),
        (
            json!({"t":"transfer","member":"m"}),
            Command::Transfer { member: "m".into() },
        ),
        (
            json!({"t":"transfer_acting","member":"m"}),
            Command::TransferActing { member: "m".into() },
        ),
        (json!({"t":"leave"}), Command::Leave),
    ];
    for (frame, expected) in cases {
        assert_eq!(command(frame.clone()), expected, "{frame}");
    }
}

#[test]
fn set_settings_is_a_partial_patch_with_a_gate_timeout_in_ms() {
    let patch = command(json!({"t":"set_settings"}));
    assert_eq!(patch, Command::SetSettings(SettingsPatch::default()));
    let patch = command(json!({
        "t":"set_settings","name":"Night","control":"host","stall_policy":"never",
        "auto_next":false,"access":"hidden","max_members":4,"gate_timeout_ms":7000
    }));
    assert_eq!(
        patch,
        Command::SetSettings(SettingsPatch {
            name: Some("Night".into()),
            control: Some(Control::Host),
            stall_policy: Some(StallPolicy::Never),
            auto_next: Some(false),
            access: Some(Access::Hidden),
            max_members: Some(4),
            gate_timeout: Some(Duration(7000 * MILLISECOND.0)),
        })
    );
}

#[test]
fn unknown_or_malformed_frames_do_not_parse() {
    for bad in [
        "not json",
        "{}",
        r#"{"t":"nope"}"#,
        r#"{"t":"play"}"#,
        r#"{"t":"play","seen_rev":"x"}"#,
        r#"{"t":"set_settings","access":"public"}"#,
        r#"{"t":"next_decision","choice":"later"}"#,
    ] {
        assert!(ClientMsg::parse(bad).is_err(), "{bad}");
    }
}

fn snapshot() -> Snapshot {
    Snapshot {
        rev: 7,
        name: "Velvet Otter".into(),
        item_id: "i1".into(),
        file_id: "f1".into(),
        phase: Phase::Paused,
        position_ms: 1500,
        anchor: Timestamp(1_000_000),
        settings: Settings {
            name: "Velvet Otter".into(),
            ..Settings::default()
        },
        host: "u1".into(),
        acting_host: None,
        waiting_on: vec![],
        changed_by: None,
        up_next: None,
    }
}

fn room_json() -> Value {
    json!({
        "rev": 7, "name": "Velvet Otter", "item_id": "i1", "file_id": "f1",
        "phase": "paused", "position_ms": 1500, "anchor": 1_000_000,
        "settings": {
            "name": "Velvet Otter", "control": "everyone", "stall_policy": "pause_once",
            "auto_next": true, "access": "open", "max_members": 8, "gate_timeout_ms": 5000
        },
        "host": "u1", "waiting_on": []
    })
}

fn to_value(msg: &ServerMsg) -> Value {
    serde_json::from_str(&msg.to_json()).expect("json")
}

#[test]
fn room_snapshots_match_the_wire_format() {
    assert_eq!(
        serde_json::to_value(RoomOut::from(&snapshot())).unwrap(),
        room_json()
    );

    let mut changed = snapshot();
    changed.changed_by = Some("u1:tv".into());
    assert_eq!(
        serde_json::to_value(RoomOut::from(&changed)).unwrap()["changed_by"],
        "u1:tv"
    );

    let mut waiting = snapshot();
    waiting.phase = Phase::Waiting {
        resume: true,
        deadline: Timestamp(1_005_000),
    };
    waiting.acting_host = Some("u2:d".into());
    waiting.waiting_on = vec!["u3:d".into()];
    waiting.up_next = Some(UpNextView {
        item_id: "i2".into(),
        at: Some(Timestamp(9)),
    });
    let v = serde_json::to_value(RoomOut::from(&waiting)).unwrap();
    assert_eq!(v["phase"], "waiting");
    assert_eq!(v["resume"], true);
    assert_eq!(v["deadline"], 1_005_000);
    assert_eq!(v["acting_host"], "u2:d");
    assert_eq!(v["waiting_on"], json!(["u3:d"]));
    assert_eq!(v["up_next"], json!({"item_id": "i2", "at": 9}));

    for (phase, name) in [(Phase::Playing, "playing"), (Phase::Ended, "ended")] {
        let mut s = snapshot();
        s.phase = phase;
        let v = serde_json::to_value(RoomOut::from(&s)).unwrap();
        assert_eq!(v["phase"], name);
        assert!(v.get("resume").is_none() && v.get("deadline").is_none());
    }
    let mut s = snapshot();
    s.up_next = Some(UpNextView {
        item_id: "i2".into(),
        at: None,
    });
    assert_eq!(
        serde_json::to_value(RoomOut::from(&s)).unwrap()["up_next"],
        json!({"item_id": "i2"})
    );
}

#[test]
fn every_server_message_matches_the_wire_format() {
    let welcome = ServerMsg::Welcome {
        member_id: "u1:d1".into(),
        server_now: 42,
        room: RoomOut::from(&snapshot()),
    };
    assert_eq!(
        to_value(&welcome),
        json!({"t":"welcome","member_id":"u1:d1","server_now":42,"room":room_json()})
    );
    assert_eq!(
        to_value(&ServerMsg::Pong {
            c0: json!(1.5),
            s1: 2,
            s2: 3
        }),
        json!({"t":"pong","c0":1.5,"s1":2,"s2":3})
    );
    assert_eq!(
        to_value(&ServerMsg::State {
            room: RoomOut::from(&snapshot())
        }),
        json!({"t":"state","room":room_json()})
    );
    assert_eq!(to_value(&ServerMsg::Resync {}), json!({"t":"resync"}));
    assert_eq!(
        to_value(&ServerMsg::error("need_code")),
        json!({"t":"error","code":"need_code"})
    );
    assert_eq!(
        to_value(&ServerMsg::Pending {
            reason: "approval".into()
        }),
        json!({"t":"pending","reason":"approval"})
    );
    assert_eq!(
        to_value(&ServerMsg::Removed {
            reason: "kicked".into()
        }),
        json!({"t":"removed","reason":"kicked"})
    );
    assert_eq!(
        to_value(&ServerMsg::Ended {
            reason: "host_ended".into()
        }),
        json!({"t":"ended","reason":"host_ended"})
    );
}

#[test]
fn room_events_become_frames() {
    let view = MemberView {
        id: "u1:d1".into(),
        user_id: "u1".into(),
        name: "Ann".into(),
        connected: true,
        gate: Gate::CatchUp,
        stalled: false,
        own_access: true,
        cant_play: Some("codec".into()),
    };
    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::Members(vec![view]))),
        json!({"t":"members","members":[{
            "id":"u1:d1","user_id":"u1","name":"Ann","connected":true,"gate":"catch_up",
            "stalled":false,"own_access":true,"cant_play":"codec"
        }]})
    );
    let mut plain = MemberView {
        id: "m".into(),
        user_id: "u".into(),
        name: "N".into(),
        connected: false,
        gate: Gate::Joining,
        stalled: true,
        own_access: false,
        cant_play: None,
    };
    let v = to_value(&ServerMsg::from_event(&ServerEvent::Members(vec![
        plain.clone()
    ])));
    assert_eq!(v["members"][0]["gate"], "joining");
    assert!(v["members"][0].get("cant_play").is_none());
    plain.gate = Gate::Normal;
    let v = to_value(&ServerMsg::from_event(&ServerEvent::Members(vec![plain])));
    assert_eq!(v["members"][0]["gate"], "normal");

    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::Resync)),
        json!({"t":"resync"})
    );
    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::Error("not_allowed"))),
        json!({"t":"error","code":"not_allowed"})
    );
    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::JoinPrompt(vec![
            "m".into()
        ]))),
        json!({"t":"join_prompt","members":["m"]})
    );
    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::SharePrompt {
            kind: "join",
            users: vec![NamedUser {
                user_id: "u".into(),
                name: "Uma".into()
            }],
            item_id: "i".into(),
            shareable: true
        })),
        json!({"t":"share_prompt","kind":"join","users":[{"user_id":"u","name":"Uma"}],"item_id":"i","shareable":true})
    );
    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::Removed("kicked"))),
        json!({"t":"removed","reason":"kicked"})
    );
    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::Ended("host_ended"))),
        json!({"t":"ended","reason":"host_ended"})
    );
}
