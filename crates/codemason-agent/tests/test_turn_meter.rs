//! What a [`TurnMeter`] records of the requests that go through its clients, and
//! what the callers of these clients see.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::cost::{PriceBook, TurnMeter};
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_llm::provider::{http_client::AnswerTimeout, live_prices};
use codemason_types::cost::{CostPurpose, CostState, ListPrice, RequestCost};
use futures::{FutureExt, Stream, StreamExt, stream};

type EventStream = Pin<Box<dyn Stream<Item = StreamEvent> + Send>>;

/// How a scripted answer goes on after its events.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Then {
    /// The stream ends.
    Ends,
    /// The stream stays open and silent.
    Silent,
    /// The provider refuses the request instead of answering.
    Refused,
    /// The provider never even starts to answer.
    NoAnswer,
    /// The same, and the client gives up waiting.
    TimedOut,
}

struct Scripted(Vec<StreamEvent>, Then);

#[async_trait::async_trait]
impl LlmClient for Scripted {
    async fn chat(&self, _request: ChatRequest) -> anyhow::Result<EventStream> {
        let events = stream::iter(self.0.clone());
        match self.1 {
            Then::Ends => Ok(Box::pin(events)),
            Then::Silent => Ok(Box::pin(events.chain(stream::pending()))),
            Then::Refused => anyhow::bail!("HTTP 429"),
            Then::NoAnswer => std::future::pending().await,
            Then::TimedOut => Err(AnswerTimeout("no answer after 5s".to_string()).into()),
        }
    }
}

/// A meter that knows the price of `priced`: $1 and $10 for a million tokens, and
/// $0.10 for cached ones. The list has the requests it reported.
fn meter() -> (TurnMeter, Arc<Mutex<Vec<RequestCost>>>) {
    let config = serde_json::json!({"prices": [{
        "model": "priced", "input_per_1m": 1.0, "output_per_1m": 10.0,
        "cache_read_per_1m": 0.1,
    }]});
    crate::pin_catalog();
    let book = PriceBook::new(&serde_json::from_value(config).expect("config"));
    let reported = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&reported);
    let meter = TurnMeter::new(book, move |cost| {
        sink.lock().expect("lock").push(cost.clone());
    });
    (meter, reported)
}

fn request() -> ChatRequest {
    serde_json::from_value(serde_json::json!({
        "model": "priced", "messages": [], "tools": [], "options": {},
    }))
    .expect("a request")
}

fn text(text: &str) -> StreamEvent {
    StreamEvent::TextDelta {
        text: text.to_string(),
    }
}

fn usage(input_tokens: u64, output_tokens: u64) -> StreamEvent {
    StreamEvent::Usage {
        input_tokens,
        output_tokens,
    }
}

fn details(cache_read_tokens: u64, cache_write_tokens: u64, cost_usd: Option<f64>) -> StreamEvent {
    StreamEvent::UsageDetails {
        cache_read_tokens,
        cache_write_tokens,
        cost_usd,
    }
}

fn finish() -> StreamEvent {
    StreamEvent::Finish {
        reason: LlmFinishReason::Stop,
    }
}

/// Events in a form that can be compared.
fn shown<'a>(events: impl IntoIterator<Item = &'a StreamEvent>) -> Vec<String> {
    events.into_iter().map(|it| format!("{it:?}")).collect()
}

/// The next event if it is there already.
fn ready(events: &mut EventStream) -> Option<StreamEvent> {
    events.next().now_or_never().flatten()
}

/// Sends a request for `purpose` and returns the stream of its answer.
async fn ask(
    meter: &TurnMeter,
    purpose: CostPurpose,
    events: &[StreamEvent],
    then: Then,
) -> EventStream {
    let client = meter.wrap(
        Arc::new(Scripted(events.to_vec(), then)),
        "testprov",
        purpose,
    );
    client.chat(request()).await.expect("a stream")
}

/// Reads as a compaction does: up to the first `Finish`.
async fn read_to_finish(mut events: EventStream) {
    while let Some(event) = events.next().await {
        if matches!(event, StreamEvent::Finish { .. }) {
            return;
        }
    }
    panic!("no finish");
}

/// The one request of a meter, which it has also reported, once.
fn only(meter: &TurnMeter, reported: &Mutex<Vec<RequestCost>>) -> RequestCost {
    let requests = meter.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(*reported.lock().expect("lock"), requests);
    requests[0].clone()
}

fn tokens(cost: &RequestCost) -> [u64; 4] {
    [
        cost.input_tokens,
        cost.output_tokens,
        cost.cache_read_tokens,
        cost.cache_write_tokens,
    ]
}

#[tokio::test]
async fn test_two_usage_events_are_one_request() {
    let (meter, reported) = meter();
    let events = [usage(950, 0), text("hi"), usage(0, 7), finish()];
    let answer = ask(&meter, CostPurpose::Chat, &events, Then::Ends).await;
    answer.collect::<Vec<_>>().await;
    let cost = only(&meter, &reported);
    assert_eq!(tokens(&cost), [950, 7, 0, 0]);
    assert_eq!(cost.state, CostState::Estimated);
    assert!((cost.cost_usd.expect("cost") - 0.001_02).abs() < 1e-12);
}

/// Some servers repeat the usage with running totals.
#[tokio::test]
async fn test_repeated_usage_is_not_added() {
    let (meter, reported) = meter();
    let events = [
        usage(100, 1),
        details(40, 3, Some(0.1)),
        usage(100, 5),
        details(60, 0, None),
        usage(100, 9),
        details(0, 0, Some(0.3)),
    ];
    let answer = ask(&meter, CostPurpose::Chat, &events, Then::Ends).await;
    answer.collect::<Vec<_>>().await;
    let cost = only(&meter, &reported);
    assert_eq!(tokens(&cost), [100, 9, 60, 3]);
    assert_eq!((cost.cost_usd, cost.state), (Some(0.3), CostState::Actual));
}

#[tokio::test]
async fn test_details_and_served_by() {
    let (meter, reported) = meter();
    let served_by = StreamEvent::ServedBy {
        provider_id: "openrouter".to_string(),
        model_id: "real".to_string(),
    };
    let events = [
        served_by,
        usage(100, 10),
        details(80, 5, Some(0.25)),
        finish(),
    ];
    let answer = ask(&meter, CostPurpose::SecurityCheck, &events, Then::Ends).await;
    answer.collect::<Vec<_>>().await;
    let cost = only(&meter, &reported);
    assert_eq!(
        (cost.provider_id.as_str(), cost.model_id.as_str()),
        ("openrouter", "real")
    );
    assert_eq!(cost.purpose, CostPurpose::SecurityCheck);
    assert_eq!(tokens(&cost), [100, 10, 80, 5]);
    assert_eq!((cost.cost_usd, cost.state), (Some(0.25), CostState::Actual));
}

#[tokio::test]
async fn test_dropped_stream_counts_as_unknown() {
    let (meter, reported) = meter();
    let mut answer = ask(&meter, CostPurpose::Chat, &[text("hi")], Then::Silent).await;
    assert_eq!(shown(&ready(&mut answer)), shown(&[text("hi")]));
    // It is there while it runs, but has not been reported yet.
    assert_eq!(meter.requests().len(), 1);
    assert!(reported.lock().expect("lock").is_empty());
    drop(answer);
    let cost = only(&meter, &reported);
    assert_eq!((cost.cost_usd, cost.state), (None, CostState::Unknown));
    assert_eq!(
        (cost.provider_id.as_str(), cost.model_id.as_str()),
        ("testprov", "priced")
    );
}

/// A usage event without a count must not make the request cost $0.
#[tokio::test]
async fn test_usage_of_nothing_is_unknown() {
    let (meter, reported) = meter();
    let answer = ask(
        &meter,
        CostPurpose::Chat,
        &[usage(0, 0), finish()],
        Then::Ends,
    )
    .await;
    answer.collect::<Vec<_>>().await;
    let cost = only(&meter, &reported);
    assert_eq!((cost.cost_usd, cost.state), (None, CostState::Unknown));
}

#[tokio::test]
async fn test_refused_request_does_not_count() {
    let (meter, reported) = meter();
    let client = meter.wrap(
        Arc::new(Scripted(Vec::new(), Then::Refused)),
        "testprov",
        CostPurpose::Chat,
    );
    let error = client.chat(request()).await.err().expect("an error");
    assert_eq!(error.to_string(), "HTTP 429");
    assert_eq!(meter.requests(), []);
    assert!(reported.lock().expect("lock").is_empty());
}

/// It was sent, so the provider can charge for it.
#[tokio::test]
async fn test_request_without_an_answer_in_time_is_unknown() {
    let (meter, reported) = meter();
    let client = Arc::new(Scripted(Vec::new(), Then::TimedOut));
    let client = meter.wrap(client, "testprov", CostPurpose::Chat);
    let error = client.chat(request()).await.err().expect("an error");
    assert_eq!(error.to_string(), "no answer after 5s");
    let cost = only(&meter, &reported);
    assert_eq!((cost.cost_usd, cost.state), (None, CostState::Unknown));
}

/// The provider can have the request when the caller stops waiting for it.
#[tokio::test(start_paused = true)]
async fn test_request_given_up_before_an_answer_is_unknown() {
    let (meter, reported) = meter();
    let client = meter.wrap(
        Arc::new(Scripted(Vec::new(), Then::NoAnswer)),
        "testprov",
        CostPurpose::GoalCheck,
    );
    let answer = tokio::time::timeout(Duration::from_secs(1), client.chat(request())).await;
    assert!(answer.is_err());
    assert_eq!(only(&meter, &reported).state, CostState::Unknown);
}

/// The cached tokens and the charge come right after the usage, so they are
/// waited for too.
#[tokio::test]
async fn test_usage_after_finish_is_seen() {
    for then in [Then::Ends, Then::Silent] {
        let (meter, reported) = meter();
        let events = [
            text("sum"),
            finish(),
            usage(1000, 100),
            details(500, 0, None),
        ];
        let answer = ask(&meter, CostPurpose::Compaction, &events, then).await;
        read_to_finish(answer).await;
        let cost = only(&meter, &reported);
        assert_eq!(tokens(&cost), [1000, 100, 500, 0]);
        assert!((cost.cost_usd.expect("cost") - 0.001_55).abs() < 1e-12);
    }
}

/// The input can come first, and the output only after the `Finish`.
#[tokio::test]
async fn test_output_after_finish_is_seen() {
    let (meter, reported) = meter();
    let events = [usage(950, 0), finish(), usage(0, 7)];
    let answer = ask(&meter, CostPurpose::Compaction, &events, Then::Silent).await;
    read_to_finish(answer).await;
    assert_eq!(tokens(&only(&meter, &reported)), [950, 7, 0, 0]);
}

/// A price list can be loaded while a request runs.
#[tokio::test]
async fn test_price_is_fixed_when_the_request_is_sent() {
    let price = |input| ListPrice {
        input,
        output: 1.0,
        ..ListPrice::default()
    };
    let record = |model: &str, input| live_prices::record("meterprov", model, price(input));
    let served_by = StreamEvent::ServedBy {
        provider_id: "meterprov".to_string(),
        model_id: "served".to_string(),
    };
    for (first, model) in [(text("a"), "priced-live"), (served_by, "served")] {
        record(model, 3.0);
        let (meter, reported) = meter();
        let events = [first, usage(1_000_000, 0), usage(1_000_000, 0)];
        let client = Arc::new(Scripted(events.to_vec(), Then::Ends));
        let client = meter.wrap(client, "meterprov", CostPurpose::Chat);
        let mut request = request();
        request.model = "priced-live".to_string();
        let mut answer = client.chat(request).await.expect("a stream");
        for _ in 0..2 {
            answer.next().await.expect("an event");
            record(model, 9.0);
        }
        drop(answer);
        let cost = only(&meter, &reported);
        assert_eq!((cost.model_id.as_str(), cost.cost_usd), (model, Some(3.0)));
    }
}

#[tokio::test(start_paused = true)]
async fn test_silence_after_finish_does_not_hang() {
    let (meter, reported) = meter();
    let events = [text("sum"), finish()];
    let answer = ask(&meter, CostPurpose::Compaction, &events, Then::Silent).await;
    let start = tokio::time::Instant::now();
    read_to_finish(answer).await;
    assert_eq!(start.elapsed().as_secs(), 2);
    assert_eq!(only(&meter, &reported).state, CostState::Unknown);
}

/// Holding back a `Finish` neither loses an event nor changes the order.
#[tokio::test(start_paused = true)]
async fn test_held_events_keep_their_order() {
    let error = StreamEvent::Error {
        message: "lost".to_string(),
    };
    let scripts = [
        vec![finish(), finish(), text("late"), usage(1, 1), finish()],
        vec![finish(), error, text("late")],
        vec![finish()],
        vec![usage(1, 1), finish(), finish()],
        vec![finish(), usage(1, 1), details(1, 0, None), text("late")],
    ];
    for events in scripts {
        for then in [Then::Ends, Then::Silent] {
            let (meter, _) = meter();
            let answer = ask(&meter, CostPurpose::GoalCheck, &events, then).await;
            let seen: Vec<_> = answer.take(events.len()).collect().await;
            assert_eq!(shown(&seen), shown(&events));
        }
    }
}

/// After an error no usage is to be expected.
#[tokio::test]
async fn test_error_after_finish_ends_the_wait() {
    let (meter, _) = meter();
    let error = StreamEvent::Error {
        message: "lost".to_string(),
    };
    let events = [finish(), error];
    let mut answer = ask(&meter, CostPurpose::Compaction, &events, Then::Silent).await;
    assert_eq!(shown(&ready(&mut answer)), shown(&[finish()]));
}

#[tokio::test]
async fn test_chat_events_pass_unchanged() {
    let (meter, reported) = meter();
    let events = [
        text("a"),
        finish(),
        text("b"),
        usage(1000, 100),
        details(500, 0, None),
        finish(),
    ];
    let mut answer = ask(&meter, CostPurpose::Chat, &events, Then::Silent).await;
    for event in &events {
        assert_eq!(shown(&ready(&mut answer)), shown([event]));
    }
    assert!(answer.next().now_or_never().is_none());
    drop(answer);
    assert_eq!(tokens(&only(&meter, &reported)), [1000, 100, 500, 0]);
}

/// The request ends with its stream, also when the caller keeps that.
#[tokio::test]
async fn test_request_ends_with_its_stream() {
    let (meter, reported) = meter();
    let mut answer = ask(&meter, CostPurpose::Chat, &[usage(1, 1)], Then::Ends).await;
    while answer.next().await.is_some() {}
    only(&meter, &reported);
    assert!(answer.next().await.is_none());
    drop(answer);
    only(&meter, &reported);
}

/// The callback may read the meter, so it runs without the meter's lock.
#[tokio::test]
async fn test_callback_can_read_the_meter() {
    let slot: Arc<Mutex<Option<TurnMeter>>> = Arc::default();
    let seen = Arc::new(Mutex::new(0));
    let (inner, count) = (Arc::clone(&slot), Arc::clone(&seen));
    crate::pin_catalog();
    let book = PriceBook::new(&codemason_config::Config::default());
    let meter = TurnMeter::new(book, move |_| {
        let meter = inner.lock().expect("lock").clone().expect("a meter");
        *count.lock().expect("lock") = meter.requests().len();
    });
    *slot.lock().expect("lock") = Some(meter.clone());
    let answer = ask(&meter, CostPurpose::Chat, &[usage(1, 1)], Then::Ends).await;
    drop(answer);
    assert_eq!(*seen.lock().expect("lock"), 1);
    // The meter and its callback hold each other.
    slot.lock().expect("lock").take();
}
