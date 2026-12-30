//! The lines between the app and `cdmn-desk`.

use codemason_desk::protocol::{Answer, Ask, Reply, Request};

#[test]
fn every_request_and_reply_survives_a_round_trip() {
    for request in [
        Request::Add,
        Request::Look { window: 3 },
        Request::Stop { window: 3 },
    ] {
        let ask = Ask { id: 7, request };
        let line = serde_json::to_string(&ask).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Ask>(&line).unwrap(), ask);
    }
    for (id, reply) in [
        (None, Reply::Ready { supported: true }),
        (Some(1), Reply::Added { window: 3 }),
        (Some(2), Reply::Cancelled),
        (Some(3), Reply::Picture { png: "AAAA".into() }),
        (Some(4), Reply::Empty),
        (Some(5), Reply::Stopped),
        (None, Reply::Closed { window: 3 }),
        (
            Some(6),
            Reply::Failed {
                reason: "a\nb".into(),
            },
        ),
    ] {
        let answer = Answer { id, reply };
        let line = serde_json::to_string(&answer).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Answer>(&line).unwrap(), answer);
    }
}

#[test]
fn a_line_that_is_no_request_is_an_error() {
    for line in [
        "",
        "{}",
        r#"{"id":1,"do":"click"}"#,
        r#"{"id":1,"do":"look"}"#,
    ] {
        assert!(serde_json::from_str::<Ask>(line).is_err(), "{line}");
    }
}
