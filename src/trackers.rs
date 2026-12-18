//! What each tracker last answered.
//!
//! librqbit retries failed announces by itself and reports the outcome only
//! through its logs, so a refusal such as "client not allowed" would never
//! reach the user. [`layer`] listens to those log events and keeps the latest
//! outcome per torrent and tracker.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

const TARGET: &str = "librqbit_tracker_comms";
const MAX_ERROR_CHARS: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum TrackerState {
    /// Announced, no answer yet.
    Contacting,
    Working {
        /// Unix time of the last good answer.
        at: i64,
    },
    Failed {
        at: i64,
        error: String,
    },
}

/// One announce loop. librqbit starts one per tracker while a torrent runs.
struct Announcer {
    url: String,
    /// Latest outcome per address: a UDP tracker is asked over IPv4 and IPv6
    /// separately. HTTP trackers use the empty string.
    outcomes: HashMap<String, TrackerState>,
}

impl Announcer {
    /// Working if any address works, otherwise the latest failure.
    fn state(&self) -> TrackerState {
        self.outcomes
            .values()
            .max_by_key(|s| match s {
                TrackerState::Contacting => (0, 0),
                TrackerState::Failed { at, .. } => (1, *at),
                TrackerState::Working { at } => (2, *at),
            })
            .cloned()
            .unwrap_or(TrackerState::Contacting)
    }
}

/// Info hash -> span id -> announce loop.
static ANNOUNCERS: LazyLock<Mutex<HashMap<String, HashMap<u64, Announcer>>>> =
    LazyLock::new(Default::default);

/// State of each tracker the torrent is announcing to, by URL. Trackers of a
/// stopped torrent are absent.
pub fn states(info_hash: &str) -> HashMap<String, TrackerState> {
    ANNOUNCERS
        .lock()
        .unwrap()
        .get(info_hash)
        .into_iter()
        .flat_map(|m| m.values())
        .map(|a| (a.url.clone(), a.state()))
        .collect()
}

/// Why the torrent gets no peers from trackers: the latest error, if every
/// tracker it announces to is failing.
pub fn failure(info_hash: &str) -> Option<String> {
    let all = ANNOUNCERS.lock().unwrap();
    let mut latest: Option<(i64, String)> = None;
    for a in all.get(info_hash)?.values() {
        let TrackerState::Failed { at, error } = a.state() else {
            return None;
        };
        if latest.as_ref().is_none_or(|l| at > l.0) {
            latest = Some((at, format!("{}: {error}", host(&a.url))));
        }
    }
    latest.map(|l| l.1)
}

/// The tracker's host only: announce URLs can contain the user's passkey.
fn host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "tracker".into())
}

/// Log layer that records tracker outcomes. Independent of `RUST_LOG`.
pub fn layer<S>() -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    TrackerLayer.with_filter(Targets::new().with_target(TARGET, Level::TRACE))
}

struct TrackerLayer;

/// Attached to the span of an announce loop.
struct LoopTag(String);
/// Attached to the span of one UDP request.
struct AddrTag(String);

impl<S> Layer<S> for TrackerLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        let fields = |names| {
            let mut f = Fields::new(names);
            attrs.record(&mut f);
            f.values
        };
        match span.name() {
            "http_tracker" | "udp_tracker" => {
                let [url, info_hash] = fields(["tracker", "info_hash"]);
                ANNOUNCERS
                    .lock()
                    .unwrap()
                    .entry(info_hash.clone())
                    .or_default()
                    .insert(
                        id.into_u64(),
                        Announcer {
                            url,
                            outcomes: HashMap::new(),
                        },
                    );
                span.extensions_mut().insert(LoopTag(info_hash));
            }
            "udp request" => {
                let [addr, _] = fields(["addr", ""]);
                span.extensions_mut().insert(AddrTag(addr));
            }
            _ => {}
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let mut f = Fields::new(["message", ""]);
        event.record(&mut f);
        let [message, _] = f.values;
        let at = chrono::Utc::now().timestamp();
        let outcome = if message.starts_with("sleeping for ")
            || message.starts_with("received announce response")
        {
            TrackerState::Working { at }
        } else if let Some(error) = error_in(&message) {
            TrackerState::Failed { at, error }
        } else {
            return;
        };

        let mut addr = String::new();
        for span in ctx.event_scope(event).into_iter().flatten() {
            let ext = span.extensions();
            if let Some(AddrTag(a)) = ext.get() {
                addr = a.clone();
            }
            if let Some(LoopTag(info_hash)) = ext.get() {
                if let Some(a) = ANNOUNCERS
                    .lock()
                    .unwrap()
                    .get_mut(info_hash)
                    .and_then(|m| m.get_mut(&span.id().into_u64()))
                {
                    a.outcomes.insert(addr, outcome);
                }
                return;
            }
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else { return };
        if let Some(LoopTag(info_hash)) = span.extensions().get() {
            let mut all = ANNOUNCERS.lock().unwrap();
            if let Some(m) = all.get_mut(info_hash) {
                m.remove(&id.into_u64());
                if m.is_empty() {
                    all.remove(info_hash);
                }
            }
        }
    }
}

/// Collects the values of two named fields.
struct Fields {
    names: [&'static str; 2],
    values: [String; 2],
}

impl Fields {
    fn new(names: [&'static str; 2]) -> Self {
        Self {
            names,
            values: Default::default(),
        }
    }
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if let Some(i) = self.names.iter().position(|n| *n == field.name()) {
            self.values[i] = format!("{value:?}");
        }
    }
}

/// The readable part of a librqbit tracker error message.
fn error_in(message: &str) -> Option<String> {
    let error = [
        "error calling tracker: ",
        "error reading announce response: ",
        "error resolving tracker: ",
    ]
    .iter()
    .find_map(|p| message.strip_prefix(p))?;
    let error = error
        .strip_prefix("tracker returned failure. Failure reason: ")
        .unwrap_or(error);
    if error.contains("deadline has elapsed") {
        return Some("no reply".into());
    }
    // reqwest adds the request URL, which can contain the user's passkey.
    let error = match error.split_once(" for url (") {
        Some((before, rest)) => match rest.split_once("): ") {
            Some((_, cause)) => format!("{before}: {cause}"),
            None => before.to_owned(),
        },
        None => error.to_owned(),
    };
    // The text comes from the tracker.
    Some(
        error
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_ERROR_CHARS)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing::{debug, debug_span, trace, trace_span};
    use tracing_subscriber::layer::SubscriberExt;

    // Same target as librqbit's events, so the layer's filter is tested too.
    macro_rules! announce_loop {
        ($name:literal, $url:expr, $hash:expr) => {
            debug_span!(target: "librqbit_tracker_comms::tracker_comms", parent: None, $name, tracker = %$url, info_hash = %$hash)
        };
    }
    macro_rules! event {
        ($($t:tt)*) => { debug!(target: "librqbit_tracker_comms::tracker_comms", $($t)*) };
    }

    fn with_layer(f: impl FnOnce()) {
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer()), f);
    }

    #[test]
    fn follows_an_http_tracker() {
        with_layer(|| {
            let url = "https://t.example/secret/announce";
            let span = announce_loop!("http_tracker", url, "http-test");
            assert_eq!(states("http-test")[url], TrackerState::Contacting);
            assert_eq!(failure("http-test"), None);

            span.in_scope(|| {
                event!(retry_in = ?1, "error calling tracker: tracker returned failure. Failure reason: Client not allowed")
            });
            assert_eq!(
                failure("http-test").as_deref(),
                Some("t.example: Client not allowed")
            );

            span.in_scope(|| event!("sleeping for {:?} after calling tracker", 1800));
            assert!(matches!(
                states("http-test")[url],
                TrackerState::Working { .. }
            ));
            assert_eq!(failure("http-test"), None);

            drop(span);
            assert!(states("http-test").is_empty());
        });
    }

    #[test]
    fn one_working_tracker_is_enough() {
        with_layer(|| {
            let a = announce_loop!("http_tracker", "http://a.example/", "two-test");
            let b = announce_loop!("http_tracker", "http://b.example/", "two-test");
            a.in_scope(|| event!("error calling tracker: tracker responded with 403"));
            assert_eq!(failure("two-test"), None); // b has not answered yet
            b.in_scope(|| event!("sleeping for 1s after calling tracker"));
            assert_eq!(failure("two-test"), None);
            b.in_scope(|| event!("error calling tracker: tracker responded with 500"));
            assert!(failure("two-test").is_some());
        });
    }

    #[test]
    fn udp_tracker_works_if_one_address_does() {
        with_layer(|| {
            let url = "udp://t.example:80/announce";
            let span = announce_loop!("udp_tracker", url, "udp-test");
            let _in = span.enter();
            let request = |addr: &str| trace_span!(target: "librqbit_tracker_comms::tracker_comms", "udp request", ?addr);
            request("v4").in_scope(
                || trace!(target: "librqbit_tracker_comms::tracker_comms", len = 3, "received announce response"),
            );
            request("v6").in_scope(|| {
                event!("error reading announce response: timeout connecting: deadline has elapsed")
            });
            assert!(matches!(
                states("udp-test")[url],
                TrackerState::Working { .. }
            ));
            request("v4")
                .in_scope(|| event!("error reading announce response: remote errored: go away"));
            assert!(failure("udp-test").is_some());
        });
    }

    #[test]
    fn errors_are_cleaned() {
        assert_eq!(error_in("sleeping"), None);
        assert_eq!(
            error_in("error calling tracker: error sending request for url (https://t.example/PASSKEY/announce?x=1): connection refused").as_deref(),
            Some("error sending request: connection refused")
        );
        assert_eq!(
            error_in(
                "error calling tracker: error sending request for url (https://t.example/PASSKEY)"
            )
            .as_deref(),
            Some("error sending request")
        );
        assert_eq!(
            error_in("error calling tracker: a\u{1b}[31mb").as_deref(),
            Some("a[31mb")
        );
    }
}
