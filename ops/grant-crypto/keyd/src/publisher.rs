//! The native-Zenoh `BundlePublisher` — E1's write onto the fabric.
//!
//! `KeyService::rotate` hands a fully-assembled, signed bundle and its
//! `keys/<release-set>/<generation>` topic to a `BundlePublisher`; this is the
//! production impl, a thin wrapper over a live Zenoh session that PUTs the bytes
//! unchanged. Publishing is the ONLY thing that touches the fabric — the crypto is
//! already done and the bundle is self-authenticating (key-service signature +
//! the write-side ACL on `keys/**`), so the transport carries opaque bytes and the
//! router is never in the trust path (design §2, brokerless).
//!
//! Synchronous by construction: Zenoh 1.x's `.wait()` API runs the session without
//! an async runtime, matching the daemon's simple poll-and-publish loop.

use std::time::{Duration, Instant};

use grant_crypto::service::{BundlePublisher, ServiceError};

use crate::daemon::GenerationStore;
use zenoh::query::{Querier, QueryTarget};
use zenoh::{Session, Wait};

/// How long [`ZenohBundlePublisher::holds`] waits for storage to finish answering.
pub const STORAGE_ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// A `BundlePublisher` backed by a live Zenoh session.
pub struct ZenohBundlePublisher {
    session: Session,
    /// Declared on `keys/**` with target `AllComplete` for the session's
    /// lifetime. Its matching status says whether a complete queryable covering
    /// all of `keys/**` (the router's storage) is routed to this session; a
    /// narrower or partial queryable does not count. A querier declared per
    /// question could ask before the router's answer to its interest arrives.
    storage: Querier<'static>,
}

impl ZenohBundlePublisher {
    /// Wrap an already-open session (the daemon shares one session for its lifetime).
    pub fn new(session: Session) -> Result<Self, ServiceError> {
        let storage = session
            .declare_querier("keys/**")
            .target(QueryTarget::AllComplete)
            .wait()
            .map_err(|e| ServiceError::Publish(format!("declare querier keys/**: {e}")))?;
        Ok(Self { session, storage })
    }

    /// Open a session from a Zenoh config and wrap it. On the fleet this config
    /// carries the key-service's mTLS identity and the router endpoints; failure to
    /// connect is a `Publish` error (nothing was ever put).
    pub fn connect(config: zenoh::Config) -> Result<Self, ServiceError> {
        let session = zenoh::open(config)
            .wait()
            .map_err(|e| ServiceError::Publish(format!("open session: {e}")))?;
        Self::new(session)
    }

    /// The bundles the fabric's `keys/**` storage holds for `rs`, as raw
    /// payloads, one per generation. Used on a release-set's first sweep so a
    /// restarted daemon continues from what it published before. An empty
    /// answer is not an error: a new release-set has no bundles yet.
    pub fn stored(&self, rs: &str) -> Result<Vec<Vec<u8>>, ServiceError> {
        let replies = self
            .session
            .get(format!("keys/{rs}/*"))
            .wait()
            .map_err(|e| ServiceError::Publish(format!("get keys/{rs}/*: {e}")))?;
        let mut out = Vec::new();
        while let Ok(Some(reply)) = replies.recv_timeout(std::time::Duration::from_secs(10)) {
            if let Ok(sample) = reply.result() {
                out.push(sample.payload().to_bytes().to_vec());
            }
        }
        Ok(out)
    }

    /// Whether storage holds a bundle on exactly `topic`, waiting up to
    /// [`STORAGE_ANSWER_TIMEOUT`].
    pub fn holds(&self, topic: &str) -> Result<bool, ServiceError> {
        self.holds_within(topic, STORAGE_ANSWER_TIMEOUT)
    }

    /// Whether storage holds a bundle on exactly `topic`. `Ok(false)` only when
    /// a complete queryable covering `keys/**` is routed to this session and
    /// the query, sent only to complete queryables, finished within `timeout`
    /// with no reply. `Err` when no such queryable is routed (a narrower or
    /// partial one does not count), when the query did not finish within
    /// `timeout`, or
    /// when storage answered with an error: in each of those, no answer is not
    /// evidence that the topic is free.
    pub fn holds_within(&self, topic: &str, timeout: Duration) -> Result<bool, ServiceError> {
        let routed = self
            .storage
            .matching_status()
            .wait()
            .map_err(|e| ServiceError::Publish(format!("matching status keys/**: {e}")))?
            .matching();
        if !routed {
            return Err(ServiceError::Publish(format!(
                "no storage answers for {topic}: no complete queryable covering keys/** is routed to this session"
            )));
        }
        // The daemon waits on its own deadline; zenoh's query timeout sits a
        // second later. A query that finishes before the deadline therefore
        // finished because every routed complete queryable sent its final, never because
        // zenoh gave up on it.
        let deadline = Instant::now() + timeout;
        let replies = self
            .session
            .get(topic.to_string())
            .target(QueryTarget::AllComplete)
            .timeout(timeout + Duration::from_secs(1))
            .wait()
            .map_err(|e| ServiceError::Publish(format!("get {topic}: {e}")))?;
        match replies.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Some(reply)) => match reply.result() {
                Ok(_) => Ok(true),
                Err(e) => Err(ServiceError::Publish(format!(
                    "get {topic}: storage answered with an error: {e:?}"
                ))),
            },
            Err(_) => Ok(false),
            Ok(None) => Err(ServiceError::Publish(format!(
                "get {topic}: storage did not finish answering within {timeout:?}"
            ))),
        }
    }

    /// Close the session, flushing any in-flight publications.
    pub fn close(self) -> Result<(), ServiceError> {
        self.session
            .close()
            .wait()
            .map_err(|e| ServiceError::Publish(format!("close session: {e}")))
    }
}

impl BundlePublisher for ZenohBundlePublisher {
    fn publish(&self, topic: &str, payload: &[u8]) -> Result<(), ServiceError> {
        self.session
            .put(topic.to_string(), payload.to_vec())
            .wait()
            .map_err(|e| ServiceError::Publish(format!("put {topic}: {e}")))
    }
}

impl GenerationStore for ZenohBundlePublisher {
    fn holds(&self, topic: &str) -> Result<bool, ServiceError> {
        ZenohBundlePublisher::holds(self, topic)
    }
}
