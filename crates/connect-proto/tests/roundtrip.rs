use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use connect_proto::*;

fn channel(id: ChannelId) -> Channel {
    Channel {
        id,
        name: format!("Ch {id}"),
        color: "#ff8800".into(),
    }
}

fn assign(channel: ChannelId) -> Assign {
    Assign {
        channel,
        talk: true,
        listen: true,
        level_db: 0.0,
        pan: 0.0,
    }
}

fn member(id: &str, assigns: Vec<Assign>) -> MemberConfig {
    MemberConfig {
        id: id.into(),
        kind: MemberKind::Person,
        person: Some("p_1".into()),
        name: format!("Member {id}"),
        assigns,
    }
}

fn show(channels: Vec<Channel>, members: Vec<MemberConfig>) -> ShowConfig {
    ShowConfig {
        show: "sh_1".into(),
        org: "org_1".into(),
        name: "Show".into(),
        version: 7,
        channels,
        members,
    }
}

fn valid_show() -> ShowConfig {
    show(
        vec![channel(1), channel(128)],
        vec![
            member("mb_aaaaaaaaaaaaaaaa", vec![assign(1), assign(128)]),
            member("mb_bbbbbbbbbbbbbbbb", vec![assign(1)]),
        ],
    )
}

fn channel_view() -> ChannelView {
    ChannelView {
        channel: channel(3),
        talk: true,
        listen: false,
        level_db: -6.0,
        pan: 0.5,
    }
}

fn show_view() -> ShowView {
    ShowView {
        name: "Show".into(),
        channels: vec![channel_view()],
    }
}

fn roundtrip<T>(value: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_string(value).unwrap();
    let back: T = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, value, "roundtrip via {json}");
}

#[test]
fn hello_json_shape() {
    let m = ClientMsg::Hello {
        v: 1,
        token: "t".into(),
        sdp_offer: "o".into(),
    };
    assert_eq!(
        serde_json::to_string(&m).unwrap(),
        r#"{"type":"hello","v":1,"token":"t","sdp_offer":"o"}"#
    );
}

#[test]
fn protocol_version_is_1() {
    assert_eq!(PROTOCOL_VERSION, 1);
}

#[test]
fn every_message_roundtrips() {
    let client = vec![
        ClientMsg::Hello {
            v: PROTOCOL_VERSION,
            token: "tok".into(),
            sdp_offer: "v=0".into(),
        },
        ClientMsg::Key {
            channel: 1,
            action: KeyAction::Down,
        },
        ClientMsg::Key {
            channel: 2,
            action: KeyAction::Up,
        },
        ClientMsg::Key {
            channel: 3,
            action: KeyAction::Latch,
        },
        ClientMsg::Key {
            channel: 4,
            action: KeyAction::Unlatch,
        },
        ClientMsg::Listen {
            channel: 5,
            on: true,
            level_db: -3.5,
        },
        ClientMsg::CallStart { to: 9 },
        ClientMsg::CallAnswer { call: 10 },
        ClientMsg::CallEnd { call: 11 },
        ClientMsg::CallKey {
            call: 12,
            down: true,
        },
        ClientMsg::Ping { t: 1234.5 },
    ];
    for m in &client {
        roundtrip(m);
    }

    let errors = [
        ErrorCode::BadVersion,
        ErrorCode::BadToken,
        ErrorCode::NotAMember,
        ErrorCode::ShowFull,
        ErrorCode::NotPermitted,
        ErrorCode::Draining,
        ErrorCode::Internal,
    ];
    let mut server = vec![
        ServerMsg::Welcome {
            session: 1,
            member: "mb_aaaaaaaaaaaaaaaa".into(),
            sdp_answer: "v=0".into(),
            show: show_view(),
        },
        ServerMsg::Config { show: show_view() },
        ServerMsg::Roster {
            sessions: vec![RosterEntry {
                session: 1,
                member: "mb_aaaaaaaaaaaaaaaa".into(),
                name: "A".into(),
            }],
        },
        ServerMsg::Talking {
            channels: vec![(1, vec![1, 2]), (128, vec![])],
        },
        ServerMsg::CallIncoming { call: 3, from: 2 },
        ServerMsg::CallUpdate {
            call: 3,
            state: CallState::Ringing,
        },
        ServerMsg::CallUpdate {
            call: 3,
            state: CallState::Active,
        },
        ServerMsg::CallUpdate {
            call: 3,
            state: CallState::Ended {
                reason: "hung up".into(),
            },
        },
        ServerMsg::Pong {
            t: 1.0,
            server_t: 2.5,
        },
    ];
    for code in errors {
        server.push(ServerMsg::Error {
            code,
            message: "m".into(),
        });
    }
    for m in &server {
        roundtrip(m);
    }

    let mut cfg = valid_show();
    cfg.members[1].kind = MemberKind::GuestLink;
    cfg.members[1].person = None;
    roundtrip(&cfg);
}

#[test]
fn wire_names_are_snake_case() {
    let j = serde_json::to_string(&ServerMsg::Error {
        code: ErrorCode::NotAMember,
        message: "x".into(),
    })
    .unwrap();
    assert_eq!(j, r#"{"type":"error","code":"not_a_member","message":"x"}"#);
    let j = serde_json::to_string(&ClientMsg::CallStart { to: 4 }).unwrap();
    assert_eq!(j, r#"{"type":"call_start","to":4}"#);
    let j = serde_json::to_string(&ServerMsg::CallUpdate {
        call: 1,
        state: CallState::Ended { reason: "r".into() },
    })
    .unwrap();
    assert_eq!(
        j,
        r#"{"type":"call_update","call":1,"state":{"type":"ended","reason":"r"}}"#
    );
    assert_eq!(
        serde_json::to_string(&MemberKind::GuestLink).unwrap(),
        r#""guest_link""#
    );
    assert_eq!(
        serde_json::to_string(&KeyAction::Unlatch).unwrap(),
        r#""unlatch""#
    );
}

#[test]
fn validate_accepts_valid_show() {
    assert_eq!(validate(&valid_show()), Ok(()));
}

#[test]
fn validate_rejects_channel_0_and_129() {
    for bad in [0, 129] {
        let cfg = show(vec![channel(1), channel(bad)], vec![]);
        assert_eq!(validate(&cfg), Err(ConfigError::ChannelId), "channel {bad}");
    }
}

#[test]
fn validate_rejects_duplicate_channel_ids() {
    let cfg = show(vec![channel(5), channel(5)], vec![]);
    assert_eq!(validate(&cfg), Err(ConfigError::DuplicateChannelId));
}

#[test]
fn validate_rejects_129_channels_and_too_many_members() {
    // 129 channels: ids cannot all be in 1..=128 and unique, but the count check comes first.
    let cfg = show((1..=129).map(|i| channel(i as ChannelId)).collect(), vec![]);
    assert_eq!(validate(&cfg), Err(ConfigError::TooManyChannels));

    let members = (0..MAX_MEMBERS + 1)
        .map(|i| member(&format!("mb_{i:016}"), vec![]))
        .collect();
    let cfg = show(vec![channel(1)], members);
    assert_eq!(validate(&cfg), Err(ConfigError::TooManyMembers));

    // The limits themselves are allowed.
    let members = (0..MAX_MEMBERS)
        .map(|i| member(&format!("mb_{i:016}"), vec![assign(1)]))
        .collect();
    let cfg = show((1..=128).map(channel).collect(), members);
    assert_eq!(validate(&cfg), Ok(()));
}

#[test]
fn validate_rejects_assign_to_missing_channel_and_out_of_range_level_and_pan() {
    let mut cfg = valid_show();
    cfg.members[0].assigns.push(assign(2));
    assert_eq!(validate(&cfg), Err(ConfigError::MissingChannel));

    for level in [-60.1, 6.1, f32::NAN] {
        let mut cfg = valid_show();
        cfg.members[0].assigns[0].level_db = level;
        assert_eq!(validate(&cfg), Err(ConfigError::Level), "level {level}");
    }
    for level in [-60.0, 6.0] {
        let mut cfg = valid_show();
        cfg.members[0].assigns[0].level_db = level;
        assert_eq!(validate(&cfg), Ok(()), "level {level}");
    }

    for pan in [-1.1, 1.1, f32::NAN] {
        let mut cfg = valid_show();
        cfg.members[0].assigns[0].pan = pan;
        assert_eq!(validate(&cfg), Err(ConfigError::Pan), "pan {pan}");
    }
    for pan in [-1.0, 1.0] {
        let mut cfg = valid_show();
        cfg.members[0].assigns[0].pan = pan;
        assert_eq!(validate(&cfg), Ok(()), "pan {pan}");
    }
}

#[test]
fn validate_rejects_duplicate_member_ids() {
    let mut cfg = valid_show();
    cfg.members[1].id = cfg.members[0].id.clone();
    assert_eq!(validate(&cfg), Err(ConfigError::DuplicateMemberId));
}

fn protocol_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/protocol")
}

fn read_ts_dir(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "ts") {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                files.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    files
}

#[test]
fn ts_bindings_are_current() {
    let tmp = tempfile::tempdir().unwrap();
    export_ts_bindings(tmp.path()).unwrap();
    let generated = read_ts_dir(tmp.path());
    assert!(
        generated.contains_key("ClientMsg.ts") && generated.contains_key("ServerMsg.ts"),
        "export produced {:?}",
        generated.keys().collect::<Vec<_>>()
    );

    let committed_dir = protocol_dir();
    if cfg!(feature = "export-ts") {
        fs::create_dir_all(&committed_dir).unwrap();
        for stale in read_ts_dir(&committed_dir).keys() {
            fs::remove_file(committed_dir.join(stale)).unwrap();
        }
        for (name, bytes) in &generated {
            fs::write(committed_dir.join(name), bytes).unwrap();
        }
    }

    let committed = read_ts_dir(&committed_dir);
    assert_eq!(
        committed.keys().collect::<Vec<_>>(),
        generated.keys().collect::<Vec<_>>(),
        "web/src/protocol is stale: run `cargo test -p connect-proto --features export-ts`"
    );
    for (name, bytes) in &generated {
        assert!(
            committed[name] == *bytes,
            "web/src/protocol/{name} is stale: run `cargo test -p connect-proto --features export-ts`"
        );
    }
}
