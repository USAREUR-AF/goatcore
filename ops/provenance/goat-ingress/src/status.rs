//! The status document a boundary node's adapter writes for the boundary
//! monitor (`goat.boundary-status/v1`, design simple-boundary-node.md §6;
//! ADR 1327 decision 7). One feed per source, `direction: inbound`.
//!
//! Counters are sampled from `Stats` when the document is written; the
//! windows and the per-minute series come from a snapshot kept at the first
//! write of each minute, so the receive path only touches atomics. The
//! document carries names, states and counts, never an address.

use crate::{Boundary, Source, Stats};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::Ordering;

/// An inbound feed with nothing published for this long is `waiting-for-input`.
pub const WAITING_AFTER_MS: u64 = 30_000;

const WINDOWS: [(&str, u64); 4] = [("1m", 1), ("15m", 15), ("1h", 60), ("24h", 1440)];
const KEEP_MINUTES: usize = 1441;

/// The counters of one source at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub received: u64,
    pub published: u64,
    pub rejected_source: u64,
    pub rejected_format: u64,
    pub rate_dropped: u64,
    pub publish_failed: u64,
    pub bytes: u64,
    pub last_receive_ms: u64,
    pub last_publish_ms: u64,
    pub last_fail_ms: u64,
}

impl Snapshot {
    pub fn of(s: &Stats) -> Self {
        let l = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
        Self {
            received: l(&s.received),
            published: l(&s.published),
            rejected_source: l(&s.wrong_sender),
            rejected_format: l(&s.lint_dropped),
            rate_dropped: l(&s.rate_dropped),
            publish_failed: l(&s.failed),
            bytes: l(&s.bytes_published),
            last_receive_ms: l(&s.last_receive_ms),
            last_publish_ms: l(&s.last_publish_ms),
            last_fail_ms: l(&s.last_fail_ms),
        }
    }

    fn counts(&self) -> [(&'static str, u64); 7] {
        [
            ("received", self.received),
            ("published", self.published),
            ("rejected_source", self.rejected_source),
            ("rejected_format", self.rejected_format),
            ("rate_dropped", self.rate_dropped),
            ("publish_failed", self.publish_failed),
            ("bytes", self.bytes),
        ]
    }

    fn since(&self, base: &Snapshot) -> Value {
        let mut m = Map::new();
        for ((k, now), (_, then)) in self.counts().iter().zip(base.counts().iter()) {
            m.insert((*k).to_string(), json!(now.saturating_sub(*then)));
        }
        Value::Object(m)
    }

    fn totals(&self) -> Value {
        self.since(&Snapshot::default())
    }
}

/// `receiving`, `waiting-for-input` or `publish-error` at `now_ms`. `stopped`
/// is the monitor's word for a document that is no longer being written.
pub fn state(now_ms: u64, s: &Snapshot) -> &'static str {
    let recent = |t: u64| t != 0 && now_ms.saturating_sub(t) <= WAITING_AFTER_MS;
    if recent(s.last_fail_ms) && s.last_fail_ms >= s.last_publish_ms {
        "publish-error"
    } else if recent(s.last_publish_ms) {
        "receiving"
    } else {
        "waiting-for-input"
    }
}

/// Per-minute snapshots of one source, oldest first.
#[derive(Debug, Default)]
pub struct History {
    minutes: VecDeque<(u64, Snapshot)>,
}

impl History {
    /// Keep the first snapshot seen in each minute.
    pub fn record(&mut self, minute: u64, s: Snapshot) {
        if self.minutes.back().is_none_or(|(m, _)| *m < minute) {
            self.minutes.push_back((minute, s));
            while self.minutes.len() > KEEP_MINUTES {
                self.minutes.pop_front();
            }
        }
    }

    /// The snapshot `back` minutes before `minute`, or the oldest kept.
    fn base(&self, minute: u64, back: u64) -> Snapshot {
        let from = minute.saturating_sub(back);
        self.minutes
            .iter()
            .find(|(m, _)| *m >= from)
            .or(self.minutes.front())
            .map(|(_, s)| *s)
            .unwrap_or_default()
    }

    /// `[[minute, published], …]` for the last 60 minutes, the current one last.
    fn per_minute(&self, now: &Snapshot) -> Vec<[u64; 2]> {
        let mut out = Vec::new();
        let v: Vec<_> = self.minutes.iter().collect();
        for (i, (m, s)) in v.iter().enumerate() {
            let next = v.get(i + 1).map(|(_, n)| n).unwrap_or(now);
            out.push([*m, next.published.saturating_sub(s.published)]);
        }
        let skip = out.len().saturating_sub(60);
        out.split_off(skip)
    }
}

/// The document for every source at `now_ms`.
pub fn document(
    b: &Boundary,
    started_ms: u64,
    now_ms: u64,
    feeds: &[(&Source, Snapshot, &History)],
) -> Value {
    let secs = |ms: u64| ms as f64 / 1000.0;
    let opt_secs = |ms: u64| {
        if ms == 0 {
            Value::Null
        } else {
            json!(secs(ms))
        }
    };
    let minute = now_ms / 60_000;
    let feeds: Vec<Value> = feeds
        .iter()
        .map(|(src, snap, hist)| {
            let mut windows = Map::new();
            for (name, back) in WINDOWS {
                windows.insert(name.to_string(), snap.since(&hist.base(minute, back)));
            }
            let cats: Vec<String> = src.cats.iter().map(|c| format!("CAT{c:03}")).collect();
            json!({
                "feed": src.feed,
                "direction": "inbound",
                "title": src.feed,
                "slot": src.slot,
                "key": src.key_pattern(),
                "port": src.listen.port(),
                "sac": src.sac,
                "sic": src.sic,
                "categories": cats,
                "rate": src.rate.map(|r| json!({"datagrams_per_s": r.datagrams_per_s, "bytes_per_s": r.bytes_per_s})),
                "state": state(now_ms, snap),
                "last_receive": opt_secs(snap.last_receive_ms),
                "last_publish": opt_secs(snap.last_publish_ms),
                "last_error": Value::Null,
                "totals": snap.totals(),
                "windows": Value::Object(windows),
                "per_minute": hist.per_minute(snap),
                "modifications": {
                    "source": "received from the outside system",
                    "input": [], "output": [], "changes": [], "unchanged": true
                },
            })
        })
        .collect();
    json!({
        "schema": "goat.boundary-status/v1",
        "kind": "simple-bn",
        "node": b.node,
        "service": "goat-ingress",
        "receiver": {"label": b.label, "transport": "udp", "format": "ASTERIX", "encryption": b.encryption},
        "started": secs(started_ms),
        "now": secs(now_ms),
        "uptime_s": now_ms.saturating_sub(started_ms) / 1000,
        "feeds": feeds,
    })
}

/// Write `doc` to `path` through a temporary file and a rename, so the
/// monitor never reads half a document.
pub fn write(path: &Path, doc: &Value) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(doc)?)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SourceConfig;

    fn src() -> Source {
        Source::from_config(&SourceConfig {
            slot: "00112233445566778899aabbccddeeff".into(),
            listen: "198.51.100.2:30048".into(),
            interface: "sbn-console".into(),
            sender: "198.51.100.1".into(),
            format: "asterix:048".into(),
            feed: Some("console".into()),
            sac: Some(7),
            rate: Some(crate::Rate {
                datagrams_per_s: 50,
                bytes_per_s: 65536,
            }),
            ..Default::default()
        })
        .unwrap()
    }

    fn boundary() -> Boundary {
        Boundary {
            node: "zagros-sbn".into(),
            label: "console".into(),
            encryption: "wireguard".into(),
            status: "/run/simple-bn/ingress.json".into(),
        }
    }

    #[test]
    fn states_follow_the_last_publish_and_the_last_failure() {
        let now = 1_000_000;
        let s = |p, f| Snapshot {
            last_publish_ms: p,
            last_fail_ms: f,
            ..Default::default()
        };
        assert_eq!(state(now, &s(0, 0)), "waiting-for-input");
        assert_eq!(state(now, &s(now - 1_000, 0)), "receiving");
        assert_eq!(state(now, &s(now - 31_000, 0)), "waiting-for-input");
        assert_eq!(state(now, &s(now - 2_000, now - 1_000)), "publish-error");
        assert_eq!(state(now, &s(now - 1_000, now - 2_000)), "receiving");
        assert_eq!(state(now, &s(0, now - 60_000)), "waiting-for-input");
    }

    #[test]
    fn the_document_is_inbound_with_counts_and_no_address() {
        let s = src();
        let mut h = History::default();
        let t0 = 60_000 * 1000;
        h.record(1000, Snapshot::default());
        let snap = Snapshot {
            received: 12,
            published: 5,
            rejected_source: 2,
            rejected_format: 3,
            rate_dropped: 2,
            bytes: 400,
            last_receive_ms: t0 + 59_000,
            last_publish_ms: t0 + 58_000,
            ..Default::default()
        };
        h.record(1001, snap);
        let doc = document(&boundary(), t0, t0 + 61_000, &[(&s, snap, &h)]);
        assert_eq!(doc["schema"], "goat.boundary-status/v1");
        let f = &doc["feeds"][0];
        assert_eq!(f["direction"], "inbound");
        assert_eq!(f["state"], "receiving");
        assert_eq!(f["totals"]["rejected_source"], 2);
        assert_eq!(f["totals"]["rejected_format"], 3);
        assert_eq!(f["totals"]["rate_dropped"], 2);
        assert_eq!(f["windows"]["1m"]["published"], 5);
        assert_eq!(f["modifications"]["unchanged"], true);
        assert_eq!(
            f["key"],
            "00112233445566778899aabbccddeeff/stream/asterix/*/raw/v1"
        );
        let text = doc.to_string();
        assert!(
            !text.contains("198.51.100"),
            "no address in the document: {text}"
        );
    }

    #[test]
    fn history_keeps_one_snapshot_per_minute_and_a_day_at_most() {
        let mut h = History::default();
        for m in 0..2000u64 {
            h.record(
                m,
                Snapshot {
                    published: m,
                    ..Default::default()
                },
            );
            h.record(
                m,
                Snapshot {
                    published: m + 1000,
                    ..Default::default()
                },
            );
        }
        assert_eq!(h.minutes.len(), KEEP_MINUTES);
        assert_eq!(h.minutes.back().unwrap().1.published, 1999);
        let pm = h.per_minute(&Snapshot {
            published: 2000,
            ..Default::default()
        });
        assert_eq!(pm.len(), 60);
        assert_eq!(pm.last().unwrap(), &[1999, 1]);
    }
}
