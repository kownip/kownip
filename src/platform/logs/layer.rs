//! The `tracing` layer that turns events into [`LogRow`]s for the writer.

use std::fmt::Write as _;
use std::sync::atomic::Ordering;
use std::sync::mpsc::SyncSender;
use std::sync::Arc;

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use super::{default_priority, level_number, LogRow, Msg, Stats};
use crate::platform::api::requestid;

/// Sends each event it sees to the writer. It never blocks: a full channel
/// drops the row and counts it in [`Stats::dropped`].
pub struct StoreLayer {
    tx: SyncSender<Msg>,
    stats: Arc<Stats>,
}

impl StoreLayer {
    pub(crate) fn new(tx: SyncSender<Msg>, stats: Arc<Stats>) -> StoreLayer {
        StoreLayer { tx, stats }
    }
}

/// The ids a request span carries, kept in the span's extensions.
#[derive(Debug, Default)]
struct RequestFields {
    request_id: Option<String>,
    client_request_id: Option<String>,
    user_id: Option<String>,
}

struct SpanVisitor<'a>(&'a mut RequestFields);

impl SpanVisitor<'_> {
    fn set(&mut self, name: &str, value: String) {
        if value.is_empty() {
            return;
        }
        match name {
            "request_id" => self.0.request_id = Some(value),
            "client_request_id" => self.0.client_request_id = Some(value),
            "user_id" => self.0.user_id = Some(value),
            _ => {}
        }
    }
}

impl Visit for SpanVisitor<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.set(field.name(), value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if matches!(field.name(), "request_id" | "client_request_id" | "user_id") {
            self.set(field.name(), format!("{value:?}"));
        }
    }
}

struct EventVisitor<'a> {
    row: &'a mut LogRow,
    priority: Option<u8>,
}

impl EventVisitor<'_> {
    fn set(&mut self, name: &'static str, value: String) {
        let id = |value: String| (!value.is_empty()).then_some(value);
        match name {
            "message" => self.row.message = value,
            "request_id" => self.row.request_id = id(value),
            "client_request_id" => self.row.client_request_id = id(value),
            "user_id" => self.row.user_id = id(value),
            "job" | "job_id" => self.row.job_id = id(value),
            "task" | "task_id" => self.row.task_id = id(value),
            "priority" => self.priority = value.parse().ok(),
            _ => self.row.fields.push((name, value)),
        }
    }
}

impl Visit for EventVisitor<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.set(field.name(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.set(field.name(), value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.set(field.name(), value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.set(field.name(), value.to_string());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        // The whole chain: the cause is often only in `source()`.
        let mut text = value.to_string();
        let mut source = value.source();
        while let Some(cause) = source {
            let _ = write!(text, ": {cause}");
            source = cause.source();
        }
        self.set(field.name(), text);
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let mut text = String::new();
        let _ = write!(text, "{value:?}");
        self.set(field.name(), text);
    }
}

impl<S> Layer<S> for StoreLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if attrs.metadata().fields().field("request_id").is_none() {
            return;
        }
        let mut fields = RequestFields::default();
        attrs.record(&mut SpanVisitor(&mut fields));
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(fields);
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            let mut extensions = span.extensions_mut();
            if let Some(fields) = extensions.get_mut::<RequestFields>() {
                values.record(&mut SpanVisitor(fields));
            }
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let meta = event.metadata();
        let level = level_number(*meta.level());
        let mut row = LogRow {
            at: crate::timestamp::Timestamp::now().0,
            level,
            target: meta.target(),
            ..LogRow::default()
        };
        let mut visitor = EventVisitor {
            row: &mut row,
            priority: None,
        };
        event.record(&mut visitor);
        let priority = visitor.priority;
        row.priority = priority
            .unwrap_or_else(|| default_priority(level))
            .min(super::priority::HIGH);

        // The event's own ids first, then the request span, then the
        // request task-local.
        if row.request_id.is_none() || row.user_id.is_none() {
            if let Some(scope) = ctx.event_scope(event) {
                for span in scope {
                    let extensions = span.extensions();
                    if let Some(fields) = extensions.get::<RequestFields>() {
                        if row.request_id.is_none() {
                            row.request_id = fields.request_id.clone();
                            row.client_request_id = fields.client_request_id.clone();
                        }
                        if row.user_id.is_none() {
                            row.user_id = fields.user_id.clone();
                        }
                        break;
                    }
                }
            }
        }
        if row.request_id.is_none() {
            if let Some(ids) = requestid::current() {
                row.request_id = Some(ids.id);
                row.client_request_id = ids.client;
            }
        }

        if self.tx.try_send(Msg::Row(Box::new(row))).is_err() {
            self.stats.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}
