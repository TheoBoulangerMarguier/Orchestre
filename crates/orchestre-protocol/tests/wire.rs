use orchestre_protocol::*;

#[test]
fn command_wire_shape_is_stable() {
    let command = Command::Answer {
        request_id: "r1".into(),
        decision: Decision::Allow,
        scope: Scope::Once,
    };
    assert_eq!(
        serde_json::to_string(&command).unwrap(),
        r#"{"type":"answer","data":{"request_id":"r1","decision":"allow","scope":"once"}}"#
    );
    assert_eq!(
        serde_json::to_string(&Command::Cancel).unwrap(),
        r#"{"type":"cancel"}"#
    );
}

#[test]
fn durable_event_has_the_log_line_shape() {
    let line = r#"{"v":1,"seq":7,"ts":"2026-12-30T16:51:02.114Z","type":"user_message","data":{"turn":1,"text":"hi"}}"#;
    let message = ServerMessage::parse(line).unwrap();
    assert!(matches!(message, ServerMessage::Durable(_)));
    assert_eq!(message.to_line(), line);
}

#[test]
fn unknown_types_and_fields_are_ignored() {
    let durable =
        r#"{"v":1,"seq":1,"ts":"t","type":"from_the_future","data":{"x":1},"extra":true}"#;
    let ServerMessage::Durable(envelope) = ServerMessage::parse(durable).unwrap() else {
        panic!("not durable");
    };
    assert_eq!(envelope.event.kind(), "from_the_future");

    let known = r#"{"v":1,"seq":2,"ts":"t","type":"user_message","data":{"turn":1,"text":"a","colour":"red"}}"#;
    assert!(ServerMessage::parse(known).is_ok());

    let live = r#"{"type":"confetti","data":{}}"#;
    assert!(matches!(
        ServerMessage::parse(live).unwrap(),
        ServerMessage::Live(LiveEvent::Unknown { .. })
    ));
}

#[test]
fn live_events_round_trip() {
    for event in [
        LiveEvent::Status {
            status: Status::RunningTool {
                name: "read".into(),
            },
        },
        LiveEvent::UsageSnapshot(UsageSnapshot::default()),
        LiveEvent::Error {
            code: ErrorCode::Busy,
            message: "a turn is running".into(),
        },
    ] {
        let message = ServerMessage::Live(event);
        assert_eq!(ServerMessage::parse(&message.to_line()).unwrap(), message);
    }
}
