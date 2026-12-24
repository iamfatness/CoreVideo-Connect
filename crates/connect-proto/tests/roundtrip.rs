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
        role: None,
        feeds: vec![],
        ifb_talk: vec![],
        controller: false,
        all_talk: false,
        tally_pin: None,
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
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: DEFAULT_DUCK_DB,
        slug: None,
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
        feeds: vec![FeedView {
            id: 2,
            name: "PGM".into(),
            color: "#00aa00".into(),
            listen: true,
            level_db: -3.0,
            pan: -0.5,
            publish: false,
        }],
        ifbs: vec![IfbView {
            id: 1,
            name: "Host IFB".into(),
            talent: "Host".into(),
        }],
        role: Some("producer".into()),
        controller: true,
        all_talk: false,
        tally: true,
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
fn protocol_version_is_2() {
    assert_eq!(PROTOCOL_VERSION, 2);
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
        ErrorCode::Busy,
        ErrorCode::RateLimited,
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
            ifbs: vec![(3, vec![4])],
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
fn validate_rejects_129_channels_and_101_members() {
    // 129 channels: ids cannot all be in 1..=128 and unique, but the count check comes first.
    let cfg = show((1..=129).map(|i| channel(i as ChannelId)).collect(), vec![]);
    assert_eq!(validate(&cfg), Err(ConfigError::TooManyChannels));

    let members = (0..101)
        .map(|i| member(&format!("mb_{i:016}"), vec![]))
        .collect();
    let cfg = show(vec![channel(1)], members);
    assert_eq!(validate(&cfg), Err(ConfigError::TooManyMembers));

    // The limits themselves are allowed.
    let members = (0..100)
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

const A: &str = "mb_aaaaaaaaaaaaaaaa";
const B: &str = "mb_bbbbbbbbbbbbbbbb";

fn feed(id: FeedId, publisher: &str) -> Feed {
    Feed {
        id,
        name: format!("Feed {id}"),
        color: "#00aa00".into(),
        publisher: publisher.into(),
    }
}

fn ifb(id: IfbId, talent: &str) -> Ifb {
    Ifb {
        id,
        name: format!("IFB {id}"),
        talent: talent.into(),
    }
}

fn feed_assign(feed: FeedId) -> FeedAssign {
    FeedAssign {
        feed,
        level_db: 0.0,
        pan: 0.0,
    }
}

/// A valid v2 show: A publishes feed 1 and keys IFB 1 into B; B listens to feeds 1 and 64.
fn valid_v2_show() -> ShowConfig {
    let mut cfg = valid_show();
    cfg.feeds = vec![feed(1, A), feed(64, B)];
    cfg.ifbs = vec![ifb(1, B), ifb(32, A)];
    cfg.members[0].ifb_talk = vec![1];
    cfg.members[0].controller = true;
    cfg.members[0].role = Some("producer".into());
    cfg.members[1].feeds = vec![feed_assign(1), feed_assign(64)];
    cfg.members[1].tally_pin = Some(MAX_TALLY_PIN);
    cfg
}

#[test]
fn v2_messages_roundtrip() {
    let client = vec![
        ClientMsg::FeedListen {
            feed: 3,
            on: true,
            level_db: Some(-6.0),
            pan: Some(-1.0),
        },
        ClientMsg::FeedListen {
            feed: 3,
            on: true,
            level_db: None,
            pan: Some(0.5),
        },
        ClientMsg::FeedListen {
            feed: 4,
            on: false,
            level_db: None,
            pan: None,
        },
        ClientMsg::FeedPublish { feed: 3, on: false },
        ClientMsg::IfbKey {
            ifb: 2,
            action: KeyAction::Latch,
        },
        ClientMsg::AllTalk {
            action: KeyAction::Down,
        },
        ClientMsg::CallSignal { channel: 7 },
        ClientMsg::MicKill { session: 9 },
    ];
    for m in &client {
        roundtrip(m);
    }
    let server = vec![
        ServerMsg::Talking {
            channels: vec![(1, vec![2])],
            ifbs: vec![(1, vec![3])],
        },
        ServerMsg::FeedState { live: vec![1, 64] },
        ServerMsg::CallSignal {
            channel: 4,
            from: 2,
        },
        ServerMsg::MicKilled { session: 5, by: 1 },
        ServerMsg::ReplyTarget {
            target: Some(Reply::Channel {
                channel: 2,
                from: 8,
            }),
        },
        ServerMsg::ReplyTarget {
            target: Some(Reply::Call { call: 3, from: 8 }),
        },
        ServerMsg::ReplyTarget { target: None },
        ServerMsg::Tally { state: None },
        ServerMsg::Tally {
            state: Some(TallyState::Program),
        },
        ServerMsg::Tally {
            state: Some(TallyState::Preview),
        },
        ServerMsg::Tally {
            state: Some(TallyState::Clear),
        },
        ServerMsg::Tally {
            state: Some(TallyState::NoSignal),
        },
        ServerMsg::Welcome {
            session: 1,
            member: A.into(),
            sdp_answer: "v=0".into(),
            show: show_view(),
        },
    ];
    for m in &server {
        roundtrip(m);
    }
    roundtrip(&valid_v2_show());
    assert_eq!(validate(&valid_v2_show()), Ok(()));
}

/// `FeedListen` without a level or pan means the feed assign's: the fields are left out on the
/// wire (JSON has no NaN), and a message without them parses.
#[test]
fn feed_listen_level_and_pan_are_optional_on_the_wire() {
    let m = ClientMsg::FeedListen {
        feed: 2,
        on: true,
        level_db: None,
        pan: None,
    };
    assert_eq!(
        serde_json::to_string(&m).unwrap(),
        r#"{"type":"feed_listen","feed":2,"on":true}"#
    );
    let parsed: ClientMsg =
        serde_json::from_str(r#"{"type":"feed_listen","feed":2,"on":true,"pan":-1.0}"#).unwrap();
    assert_eq!(
        parsed,
        ClientMsg::FeedListen {
            feed: 2,
            on: true,
            level_db: None,
            pan: Some(-1.0),
        }
    );
    let explicit_null: ClientMsg =
        serde_json::from_str(r#"{"type":"feed_listen","feed":2,"on":true,"level_db":null}"#)
            .unwrap();
    assert_eq!(explicit_null, m);
    assert_eq!(
        serde_json::to_string(&ClientMsg::FeedListen {
            feed: 2,
            on: true,
            level_db: Some(-6.0),
            pan: Some(0.0),
        })
        .unwrap(),
        r#"{"type":"feed_listen","feed":2,"on":true,"level_db":-6.0,"pan":0.0}"#
    );
}

#[test]
fn talking_json_shape() {
    let m = ServerMsg::Talking {
        channels: vec![(1, vec![2])],
        ifbs: vec![(1, vec![3])],
    };
    assert_eq!(
        serde_json::to_string(&m).unwrap(),
        r#"{"type":"talking","channels":[[1,[2]]],"ifbs":[[1,[3]]]}"#
    );
    assert_eq!(
        serde_json::to_string(&TallyState::NoSignal).unwrap(),
        r#""no_signal""#
    );
    assert_eq!(
        serde_json::to_string(&ClientMsg::IfbKey {
            ifb: 1,
            action: KeyAction::Down
        })
        .unwrap(),
        r#"{"type":"ifb_key","ifb":1,"action":"down"}"#
    );
    assert_eq!(
        serde_json::to_string(&ErrorCode::RateLimited).unwrap(),
        r#""rate_limited""#
    );
}

/// A phase 0 Worker's config (no feeds, IFBs, duck, slug or member extras) still parses: nothing granted,
/// duck at the default.
#[test]
fn v1_config_json_parses_with_nothing_granted() {
    let json = r##"{"show":"sh_1","org":"org_1","name":"Show","version":3,
        "channels":[{"id":1,"name":"Ch 1","color":"#ff8800"}],
        "members":[{"id":"mb_aaaaaaaaaaaaaaaa","kind":"person","person":"p_1","name":"A",
                    "assigns":[{"channel":1,"talk":true,"listen":true,"level_db":0.0,"pan":0.0}]}]}"##;
    let cfg: ShowConfig = serde_json::from_str(json).unwrap();
    assert!(cfg.feeds.is_empty() && cfg.ifbs.is_empty());
    assert_eq!(cfg.ifb_duck_db, DEFAULT_DUCK_DB);
    // An older Worker sends no slug.
    assert_eq!(cfg.slug, None);
    let m = &cfg.members[0];
    assert!(m.feeds.is_empty() && m.ifb_talk.is_empty());
    assert!(!m.controller && !m.all_talk);
    assert_eq!((m.role.clone(), m.tally_pin), (None, None));
    assert_eq!(validate(&cfg), Ok(()));
}

#[test]
fn validate_rejects_feed_0_65_and_65_feeds() {
    for bad in [0, 65] {
        let mut cfg = valid_v2_show();
        cfg.feeds.push(feed(bad, A));
        assert_eq!(validate(&cfg), Err(ConfigError::FeedId), "feed {bad}");
    }
    let mut cfg = valid_v2_show();
    cfg.feeds.push(feed(1, B));
    assert_eq!(validate(&cfg), Err(ConfigError::DuplicateFeedId));

    let mut cfg = valid_v2_show();
    cfg.feeds = (1..=65).map(|i| feed(i as FeedId, A)).collect();
    assert_eq!(validate(&cfg), Err(ConfigError::TooManyFeeds));
    // The limit itself is allowed.
    cfg.feeds.pop();
    assert_eq!(cfg.feeds.len(), MAX_FEEDS);
    assert_eq!(validate(&cfg), Ok(()));

    // A feed assign to a feed the show does not have, or out-of-range level and pan.
    let mut cfg = valid_v2_show();
    cfg.members[0].feeds.push(feed_assign(2));
    assert_eq!(validate(&cfg), Err(ConfigError::MissingFeed));
    for level in [-60.1, 6.1, f32::NAN] {
        let mut cfg = valid_v2_show();
        cfg.members[1].feeds[0].level_db = level;
        assert_eq!(validate(&cfg), Err(ConfigError::Level), "level {level}");
    }
    for pan in [-1.1, 1.1, f32::NAN] {
        let mut cfg = valid_v2_show();
        cfg.members[1].feeds[0].pan = pan;
        assert_eq!(validate(&cfg), Err(ConfigError::Pan), "pan {pan}");
    }
}

#[test]
fn validate_rejects_ifb_0_33_and_33_ifbs() {
    for bad in [0, 33] {
        let mut cfg = valid_v2_show();
        cfg.ifbs.push(ifb(bad, A));
        assert_eq!(validate(&cfg), Err(ConfigError::IfbId), "ifb {bad}");
    }
    let mut cfg = valid_v2_show();
    cfg.ifbs.push(ifb(32, B));
    assert_eq!(validate(&cfg), Err(ConfigError::DuplicateIfbId));

    let mut cfg = valid_v2_show();
    cfg.ifbs = (1..=33).map(|i| ifb(i as IfbId, B)).collect();
    assert_eq!(validate(&cfg), Err(ConfigError::TooManyIfbs));
    cfg.ifbs.pop();
    assert_eq!(cfg.ifbs.len(), MAX_IFBS);
    assert_eq!(validate(&cfg), Ok(()));

    let mut cfg = valid_v2_show();
    cfg.members[0].ifb_talk.push(2);
    assert_eq!(validate(&cfg), Err(ConfigError::MissingIfb));
}

#[test]
fn validate_rejects_missing_feed_ifb_publisher_and_talent() {
    let mut cfg = valid_v2_show();
    cfg.feeds[0].publisher = "mb_nobody".into();
    assert_eq!(validate(&cfg), Err(ConfigError::MissingMember));

    let mut cfg = valid_v2_show();
    cfg.ifbs[0].talent = "mb_nobody".into();
    assert_eq!(validate(&cfg), Err(ConfigError::MissingMember));
}

#[test]
fn validate_rejects_duck_above_0_or_below_minus_40() {
    for duck in [0.1, -40.1, f32::NAN, f32::INFINITY] {
        let mut cfg = valid_v2_show();
        cfg.ifb_duck_db = duck;
        assert_eq!(validate(&cfg), Err(ConfigError::Duck), "duck {duck}");
    }
    for duck in [MIN_DUCK_DB, MAX_DUCK_DB, DEFAULT_DUCK_DB] {
        let mut cfg = valid_v2_show();
        cfg.ifb_duck_db = duck;
        assert_eq!(validate(&cfg), Ok(()), "duck {duck}");
    }
    assert_eq!(
        (MIN_DUCK_DB, MAX_DUCK_DB, DEFAULT_DUCK_DB),
        (-40.0, 0.0, -12.0)
    );
}

#[test]
fn validate_rejects_tally_pin_over_99999999() {
    let mut cfg = valid_v2_show();
    cfg.members[0].tally_pin = Some(100_000_000);
    assert_eq!(validate(&cfg), Err(ConfigError::TallyPin));
    cfg.members[0].tally_pin = Some(99_999_999);
    assert_eq!(validate(&cfg), Ok(()));
    assert_eq!(MAX_TALLY_PIN, 99_999_999);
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
