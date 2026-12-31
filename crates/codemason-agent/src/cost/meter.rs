//! Meters the requests of a turn.
//!
//! [`TurnMeter::wrap`] puts a client around another one. Every request that goes
//! through it is recorded, whoever sends it, also one that is given up before its
//! answer ends: that is seen when its stream is dropped.
//!
//! Dependencies: `crate::cost::PriceBook`, `codemason_llm` (the client trait),
//! `codemason_types::cost`, `tokio` (a timer).

use std::collections::VecDeque;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use chrono::{DateTime, Utc};
use codemason_llm::providers::http_client::is_answer_timeout;
use codemason_types::cost::{CostPurpose, ListPrice, RequestCost};
use futures::Stream;
use tokio::time::Sleep;

use super::{PriceBook, RequestUsage, price::cost_of};
use crate::llm::{ChatRequest, LlmClient, StreamEvent};

/// How long a `Finish` waits for the output count that comes after it.
const USAGE_WAIT: Duration = Duration::from_secs(2);

type EventStream = Pin<Box<dyn Stream<Item = StreamEvent> + Send>>;

/// Records what the requests of one turn used and cost. A clone is a handle to
/// the same meter.
#[derive(Clone)]
pub struct TurnMeter(Arc<Meter>);

struct Meter {
    book: PriceBook,
    on_request: Box<dyn Fn(&RequestCost) + Send + Sync>,
    /// In the order in which they were sent; `None` for one that was refused.
    requests: Mutex<Vec<Option<RequestCost>>>,
}

impl fmt::Debug for TurnMeter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnMeter").finish_non_exhaustive()
    }
}

impl TurnMeter {
    /// Creates a meter.
    ///
    /// # Arguments
    ///
    /// * `book` - the prices that apply to all its requests.
    /// * `on_request` - called once for each request, when it has ended.
    pub fn new(book: PriceBook, on_request: impl Fn(&RequestCost) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Meter {
            book,
            on_request: Box::new(on_request),
            requests: Mutex::default(),
        }))
    }

    /// Returns a client that sends its requests through `client` and records them.
    ///
    /// For a `purpose` other than [`CostPurpose::Chat`] a `Finish` that comes
    /// before the output count is held back for a moment: who asked stops reading
    /// there, and some providers send the count after it.
    ///
    /// # Arguments
    ///
    /// * `client` - the client to send with. It must not be a metered one, or its
    ///   requests count twice.
    /// * `provider_id` - the provider that is asked.
    /// * `purpose` - what the requests are made for.
    #[must_use]
    pub fn wrap(
        &self,
        client: Arc<dyn LlmClient>,
        provider_id: &str,
        purpose: CostPurpose,
    ) -> Arc<dyn LlmClient> {
        Arc::new(MeteredClient {
            client,
            meter: self.clone(),
            provider_id: provider_id.to_string(),
            purpose,
        })
    }

    /// The requests so far, in the order in which they were sent. One that still
    /// runs is there with what is known about it by now; one that the provider
    /// refused is not.
    #[must_use]
    pub fn requests(&self) -> Vec<RequestCost> {
        self.lock().iter().flatten().cloned().collect()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Option<RequestCost>>> {
        self.0
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// A client whose requests are recorded.
struct MeteredClient {
    client: Arc<dyn LlmClient>,
    meter: TurnMeter,
    provider_id: String,
    purpose: CostPurpose,
}

#[async_trait::async_trait]
impl LlmClient for MeteredClient {
    async fn chat(&self, request: ChatRequest) -> anyhow::Result<EventStream> {
        let usage = RequestUsage {
            provider_id: self.provider_id.clone(),
            model_id: request.model.clone(),
            ..RequestUsage::default()
        };
        // Recorded before the answer: when the caller gives up waiting for it,
        // the provider may have the request already.
        let record = Record::open(&self.meter, usage, self.purpose);
        match self.client.chat(request).await {
            Ok(events) => Ok(Box::pin(MeteredStream {
                events: Some(events),
                record: Some(record),
                may_hold: self.purpose != CostPurpose::Chat,
                hold: None,
                ready: VecDeque::new(),
            })),
            Err(e) => {
                // One that was not answered in time may have been billed.
                if !is_answer_timeout(&e) {
                    record.refused();
                }
                Err(e)
            }
        }
    }
}

/// The record of one request. Dropping it ends the request.
struct Record {
    meter: TurnMeter,
    /// Its place in [`Meter::requests`].
    index: usize,
    usage: RequestUsage,
    purpose: CostPurpose,
    /// When it was sent, which decides its price.
    at: DateTime<Utc>,
    /// The price of its model, looked up once: a price list that is loaded while
    /// it runs does not change it.
    list_price: Option<ListPrice>,
}

impl Record {
    fn open(meter: &TurnMeter, usage: RequestUsage, purpose: CostPurpose) -> Self {
        let at = Utc::now();
        let book = &meter.0.book;
        let mut record = Self {
            meter: meter.clone(),
            index: 0,
            list_price: book.list_price(&usage.provider_id, &usage.model_id, at),
            usage,
            purpose,
            at,
        };
        let cost = record.cost();
        let mut requests = meter.lock();
        record.index = requests.len();
        requests.push(Some(cost));
        drop(requests);
        record
    }

    /// The provider refused the request, so it does not count.
    fn refused(self) {
        self.store(None);
    }

    /// Takes over what `event` says about the request. A server can repeat its
    /// usage with running totals, or send the input first and the output later, so
    /// a count that is not zero replaces the one before.
    fn observe(&mut self, event: &StreamEvent) {
        let usage = &mut self.usage;
        let update = |count: &mut u64, newest: u64| {
            if newest > 0 {
                *count = newest;
            }
        };
        match event {
            StreamEvent::Usage {
                input_tokens,
                output_tokens,
            } => {
                update(&mut usage.input_tokens, *input_tokens);
                update(&mut usage.output_tokens, *output_tokens);
                // Without a count it says nothing, and must not read as $0.
                usage.reported |= *input_tokens > 0 || *output_tokens > 0;
            }
            StreamEvent::UsageDetails {
                cache_read_tokens,
                cache_write_tokens,
                cost_usd,
            } => {
                update(&mut usage.cache_read_tokens, *cache_read_tokens);
                update(&mut usage.cache_write_tokens, *cache_write_tokens);
                usage.reported_usd = cost_usd.or(usage.reported_usd);
            }
            StreamEvent::ServedBy {
                provider_id,
                model_id,
            } => {
                usage.provider_id.clone_from(provider_id);
                usage.model_id.clone_from(model_id);
                let book = &self.meter.0.book;
                self.list_price = book.list_price(provider_id, model_id, self.at);
            }
            _ => return,
        }
        self.store(Some(self.cost()));
    }

    /// The request at its price.
    fn cost(&self) -> RequestCost {
        let (cost_usd, state) = cost_of(&self.usage, self.list_price.as_ref());
        let usage = &self.usage;
        RequestCost {
            provider_id: usage.provider_id.clone(),
            model_id: usage.model_id.clone(),
            purpose: self.purpose,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            cost_usd,
            state,
        }
    }

    fn store(&self, cost: Option<RequestCost>) {
        if let Some(request) = self.meter.lock().get_mut(self.index) {
            *request = cost;
        }
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        let cost = self.meter.lock().get(self.index).cloned().flatten();
        // The meter is not locked any more, so the callback may read it.
        if let Some(cost) = cost {
            (self.meter.0.on_request)(&cost);
        }
    }
}

/// The events of a request, on their way to who asked.
struct MeteredStream {
    /// `None` once it has ended.
    events: Option<EventStream>,
    /// `None` once the request has ended.
    record: Option<Record>,
    /// Whether a `Finish` before the output count is to be held back.
    may_hold: bool,
    /// Runs while events are held back.
    hold: Option<Pin<Box<Sleep>>>,
    /// Events that were held back, oldest first.
    ready: VecDeque<StreamEvent>,
}

impl MeteredStream {
    fn has_output(&self) -> bool {
        self.record
            .as_ref()
            .is_some_and(|it| it.usage.output_tokens > 0)
    }

    /// Decides whether `event` goes on now; if not, it is held back.
    fn pass(&mut self, event: StreamEvent) -> Option<StreamEvent> {
        if let Some(record) = &mut self.record {
            record.observe(&event);
        }
        if self.hold.is_some() {
            // The cached tokens and the charge follow the usage at once.
            let is_usage = matches!(
                event,
                StreamEvent::Usage { .. } | StreamEvent::UsageDetails { .. }
            );
            if matches!(event, StreamEvent::Error { .. }) || (self.has_output() && !is_usage) {
                self.hold = None;
            }
            self.ready.push_back(event);
            return None;
        }
        if self.may_hold && matches!(event, StreamEvent::Finish { .. }) && !self.has_output() {
            self.may_hold = false;
            self.hold = Some(Box::pin(tokio::time::sleep(USAGE_WAIT)));
            self.ready.push_back(event);
            return None;
        }
        Some(event)
    }
}

impl Stream for MeteredStream {
    type Item = StreamEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<StreamEvent>> {
        let this = self.get_mut();
        loop {
            if this.hold.is_none()
                && let Some(event) = this.ready.pop_front()
            {
                return Poll::Ready(Some(event));
            }
            let Some(events) = &mut this.events else {
                return Poll::Ready(None);
            };
            match events.as_mut().poll_next(cx) {
                Poll::Ready(Some(event)) => {
                    if let Some(event) = this.pass(event) {
                        return Poll::Ready(Some(event));
                    }
                }
                Poll::Ready(None) => {
                    this.events = None;
                    this.record = None;
                    this.hold = None;
                }
                Poll::Pending => {
                    let has_output = this.has_output();
                    let Some(timer) = &mut this.hold else {
                        return Poll::Pending;
                    };
                    if !has_output && timer.as_mut().poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                    this.hold = None;
                }
            }
        }
    }
}
