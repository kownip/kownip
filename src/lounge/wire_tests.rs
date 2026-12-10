use serde_json::{json, Value};

use super::*;
use crate::lounge::room::{NamedUser, Settings, UpNextView};
use moss_platform::timestamp::Timestamp;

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
        (
            json!({"t":"set_item","item_id":"i2","file_id":"f2"}),
            Command::SetItem {
                item_id: "i2".into(),
                file_id: Some("f2".into()),
            },
        ),
        (
            json!({"t":"set_item","item_id":"i2"}),
            Command::SetItem {
                item_id: "i2".into(),
                file_id: None,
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
        (json!({"t":"clear_item"}), Command::ClearItem),
        (json!({"t":"here"}), Command::Here),
        (json!({"t":"away"}), Command::Away),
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
        (json!({"t":"end"}), Command::End),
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
        item_id: Some("i1".into()),
        file_id: Some("f1".into()),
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

    for (phase, name) in [
        (Phase::Playing, "playing"),
        (Phase::Ended, "ended"),
        (Phase::Idle, "idle"),
    ] {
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
fn an_idle_room_has_null_item_and_file() {
    let mut s = snapshot();
    s.phase = Phase::Idle;
    s.item_id = None;
    s.file_id = None;
    s.position_ms = 0;
    let v = serde_json::to_value(RoomOut::from(&s)).unwrap();
    assert_eq!(v["phase"], "idle");
    assert!(v["item_id"].is_null() && v["file_id"].is_null(), "{v}");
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
        watching: true,
        gate: Gate::CatchUp,
        stalled: false,
        own_access: true,
        cant_play: Some("codec".into()),
    };
    assert_eq!(
        to_value(&ServerMsg::from_event(&ServerEvent::Members(vec![view]))),
        json!({"t":"members","members":[{
            "id":"u1:d1","user_id":"u1","name":"Ann","connected":true,"watching":true,"gate":"catch_up",
            "stalled":false,"own_access":true,"cant_play":"codec"
        }]})
    );
    let mut plain = MemberView {
        id: "m".into(),
        user_id: "u".into(),
        name: "N".into(),
        connected: false,
        watching: false,
        gate: Gate::Joining,
        stalled: true,
        own_access: false,
        cant_play: None,
    };
    let v = to_value(&ServerMsg::from_event(&ServerEvent::Members(vec![
        plain.clone()
    ])));
    assert_eq!(v["members"][0]["gate"], "joining");
    assert_eq!(v["members"][0]["watching"], false);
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

// ---- the shared examples (plan 4.1) ----
//
// `wire_examples.json` holds one frame per message type. kow keeps a copy and
// checks its own types and builders against it, so both sides test one format.

const CLIENT_TYPES: [&str; 32] = [
    "hello",
    "ping",
    "play",
    "pause",
    "seek",
    "ready",
    "buffering",
    "buffered",
    "in_sync",
    "restarting",
    "cant_play",
    "rejoin_gate",
    "report",
    "wait_for",
    "resume_now",
    "next_now",
    "set_item",
    "clear_item",
    "here",
    "away",
    "cancel_next",
    "next_decision",
    "share",
    "share_decision",
    "invite",
    "uninvite",
    "kick",
    "transfer",
    "transfer_acting",
    "leave",
    "end",
    "set_settings",
];

const SERVER_TYPES: [&str; 11] = [
    "welcome",
    "pong",
    "state",
    "members",
    "resync",
    "error",
    "join_prompt",
    "share_prompt",
    "removed",
    "ended",
    "pending",
];

fn examples() -> Value {
    serde_json::from_str(include_str!("wire_examples.json")).expect("wire_examples.json")
}

fn example_keys(side: &Value) -> Vec<String> {
    let mut keys: Vec<String> = side.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

fn sorted(types: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = types.iter().map(|t| t.to_string()).collect();
    v.sort();
    v
}

/// Every string and number in `v`, except the message type.
fn leaves(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Number(n) => out.push(n.to_string()),
        Value::Array(a) => a.iter().for_each(|x| leaves(x, out)),
        Value::Object(o) => o
            .iter()
            .filter(|(k, _)| k.as_str() != "t")
            .for_each(|(_, x)| leaves(x, out)),
        _ => {}
    }
}

#[test]
fn the_examples_hold_one_frame_for_every_client_and_server_type() {
    let ex = examples();
    assert_eq!(example_keys(&ex["client"]), sorted(&CLIENT_TYPES));
    assert_eq!(example_keys(&ex["server"]), sorted(&SERVER_TYPES));
    for side in ["client", "server"] {
        for (name, frame) in ex[side].as_object().unwrap() {
            assert_eq!(frame["t"], name.as_str(), "{side}.{name}");
        }
    }
}

#[test]
fn every_client_example_parses_and_no_field_is_ignored() {
    let ex = examples();
    for (name, frame) in ex["client"].as_object().unwrap() {
        let msg = ClientMsg::parse(&frame.to_string()).unwrap_or_else(|e| panic!("{name}: {e}"));
        // Unknown fields are ignored by the parser, so a frame with a wrong
        // shape (`set_settings {settings: {...}}`) would parse as an empty
        // patch. Every value of the example must reach the parsed message.
        // A string shows quoted (`"u7:dev-a"`); an enum value shows as its
        // variant (`catch_up` as `CatchUp`).
        let parsed = format!("{msg:?}");
        let plain = parsed.to_lowercase().replace('_', "");
        let mut values = Vec::new();
        leaves(frame, &mut values);
        for value in values {
            let variant = value.to_lowercase().replace('_', "");
            assert!(
                parsed.contains(&format!("{value:?}"))
                    || parsed.contains(&value)
                    || plain.contains(&variant),
                "{name}: {value} did not reach {parsed}"
            );
        }
    }
}

#[test]
fn the_set_settings_example_is_flat() {
    let frame = &examples()["client"]["set_settings"];
    let nested = json!({"t": "set_settings", "settings": frame.clone()});
    // The old kow bug: the nested shape parses, and changes nothing.
    assert_eq!(
        command(nested),
        Command::SetSettings(SettingsPatch::default())
    );
    assert_ne!(
        command(frame.clone()),
        Command::SetSettings(SettingsPatch::default())
    );
}

#[test]
fn every_server_example_is_what_moss_sends() {
    use moss_platform::timestamp::SECOND;
    let ex = examples();
    let server = &ex["server"];

    let mut welcome_room = snapshot();
    welcome_room.name = "Velvet Otter".into();
    welcome_room.item_id = Some("item-1".into());
    welcome_room.file_id = Some("file-1".into());
    welcome_room.anchor = Timestamp(1_793_275_199_000);
    let welcome = ServerMsg::Welcome {
        member_id: "u1:dev-4242".into(),
        server_now: 1_793_275_200_000,
        room: RoomOut::from(&welcome_room),
    };

    let mut state_room = snapshot();
    state_room.rev = 9;
    state_room.item_id = Some("item-2".into());
    state_room.file_id = Some("file-2".into());
    state_room.phase = Phase::Waiting {
        resume: true,
        deadline: Timestamp(1_793_275_205_000),
    };
    state_room.position_ms = 90_000;
    state_room.anchor = Timestamp(1_793_275_200_000);
    state_room.settings = Settings {
        name: "Velvet Otter".into(),
        control: Control::Host,
        stall_policy: StallPolicy::Always,
        auto_next: false,
        access: Access::Hidden,
        max_members: 16,
        gate_timeout: Duration(30 * SECOND.0),
    };
    state_room.acting_host = Some("u2:dev-a".into());
    state_room.waiting_on = vec!["u3:dev-b".into()];
    state_room.changed_by = Some("u2:dev-a".into());
    state_room.up_next = Some(UpNextView {
        item_id: "item-3".into(),
        at: Some(Timestamp(1_793_275_260_000)),
    });

    let members = ServerMsg::from_event(&ServerEvent::Members(vec![
        MemberView {
            id: "u1:dev-4242".into(),
            user_id: "u1".into(),
            name: "Ann".into(),
            connected: true,
            watching: true,
            gate: Gate::CatchUp,
            stalled: false,
            own_access: true,
            cant_play: Some("no_codec".into()),
        },
        MemberView {
            id: "u3:dev-b".into(),
            user_id: "u3".into(),
            name: "Ben".into(),
            connected: false,
            watching: false,
            gate: Gate::Joining,
            stalled: true,
            own_access: false,
            cant_play: None,
        },
    ]));
    let share_prompt = ServerMsg::from_event(&ServerEvent::SharePrompt {
        kind: "join",
        users: vec![NamedUser {
            user_id: "u3".into(),
            name: "Ben".into(),
        }],
        item_id: "item-1".into(),
        shareable: true,
    });

    let built: Vec<(&str, ServerMsg)> = vec![
        ("welcome", welcome),
        (
            "pong",
            ServerMsg::Pong {
                c0: json!(4242.5),
                s1: 1_793_275_200_010,
                s2: 1_793_275_200_011,
            },
        ),
        (
            "state",
            ServerMsg::State {
                room: RoomOut::from(&state_room),
            },
        ),
        ("members", members),
        ("resync", ServerMsg::from_event(&ServerEvent::Resync)),
        (
            "error",
            ServerMsg::from_event(&ServerEvent::Error("not_allowed")),
        ),
        (
            "join_prompt",
            ServerMsg::from_event(&ServerEvent::JoinPrompt(vec!["u3:dev-b".into()])),
        ),
        ("share_prompt", share_prompt),
        (
            "removed",
            ServerMsg::from_event(&ServerEvent::Removed("kicked")),
        ),
        (
            "ended",
            ServerMsg::from_event(&ServerEvent::Ended("host_ended")),
        ),
        (
            "pending",
            ServerMsg::Pending {
                reason: "approval".into(),
            },
        ),
    ];
    assert_eq!(built.len(), SERVER_TYPES.len());
    for (name, msg) in built {
        assert_eq!(to_value(&msg), server[name], "{name}");
    }

    // The variants: an idle room, a share prompt about a new title, and the
    // error an idle room gives.
    let variants = &ex["server_variants"];
    let mut idle_room = snapshot();
    idle_room.rev = 1;
    idle_room.phase = Phase::Idle;
    idle_room.item_id = None;
    idle_room.file_id = None;
    idle_room.position_ms = 0;
    idle_room.anchor = Timestamp(1_793_275_199_000);
    let idle = ServerMsg::Welcome {
        member_id: "u1:dev-4242".into(),
        server_now: 1_793_275_200_000,
        room: RoomOut::from(&idle_room),
    };
    let item_prompt = ServerMsg::from_event(&ServerEvent::SharePrompt {
        kind: "item",
        users: vec![NamedUser {
            user_id: "u3".into(),
            name: "Ben".into(),
        }],
        item_id: "item-4242".into(),
        shareable: false,
    });
    let built = [
        ("welcome_idle", idle),
        ("share_prompt_item", item_prompt),
        (
            "error_no_title",
            ServerMsg::from_event(&ServerEvent::Error("no_title")),
        ),
        // The socket sends this itself when the session ends.
        ("error_unauthenticated", ServerMsg::error("unauthenticated")),
    ];
    let names: Vec<&str> = built.iter().map(|(n, _)| *n).collect();
    let mut keys: Vec<String> = example_keys(variants);
    keys.retain(|k| k != "_note");
    assert_eq!(keys, sorted(&names));
    for (name, msg) in built {
        assert_eq!(to_value(&msg), variants[name], "{name}");
    }
}
