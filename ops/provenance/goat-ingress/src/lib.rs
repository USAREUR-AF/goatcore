//! goat-ingress: the ingress adapter for keyless sources (ADR 1251,
//! docs/design/pod-carriage-and-provenance.md §3, §7.3).
//!
//! A keyless source (a radar, a legacy feed) is enrolled with its own slot and
//! a custodian but holds no key. The adapter is a machine with its own slot
//! and certificate. For each declared source it listens on one UDP port,
//! accepts datagrams only from the declared sender, checks ASTERIX block
//! framing, and publishes each frame under the source's slot on
//!
//! ```text
//! <source-slot>/stream/asterix/<cat>/raw/v1            (volatile = false, default)
//! volatile/<source-slot>/stream/asterix/<cat>/raw/v1   (volatile = true)
//! ```
//!
//! with an `adapter-attested` `prov` in the sample attachment naming the
//! source slot, the interface, the port and the sender address.
//!
//! On a simple boundary node (ADR 1327) the configuration carries a
//! `[boundary]` table: every source then listens on one declared address (the
//! link's tunnel address, never a wildcard), declares a rate ceiling, and the
//! adapter writes a `goat.boundary-status/v1` document for the boundary
//! monitor (`status`).

pub mod asterix;
pub mod status;

use goat_provenance::{attach, sign, SignedGrade, Signer, Via};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// The adapter configuration file (TOML).
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The adapter's own goat context directory, as `goat` writes it:
    /// `profile.toml` (with `router_endpoint`), `mtls.cert.pem`,
    /// `mtls.key.pem`, `ca-roots.pem`.
    pub context: PathBuf,
    /// Overrides `router_endpoint` from the context's `profile.toml`.
    #[serde(default)]
    pub router: Option<String>,
    /// Present when the adapter runs on a simple boundary node (ADR 1327).
    #[serde(default)]
    pub boundary: Option<Boundary>,
    #[serde(rename = "source", default)]
    pub sources: Vec<SourceConfig>,
}

/// The simple boundary node this adapter receives for (ADR 1327). With it, every
/// source must listen on a specific address and declare a rate ceiling, and the
/// adapter writes its status document for the boundary monitor.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Boundary {
    /// The boundary host's name, shown by the monitor.
    pub node: String,
    /// The outside system's label (the link's `receiver.label`), never its address.
    pub label: String,
    /// The link's encryption: `wireguard` (stage 1) or `ipsec` (stage 2).
    pub encryption: String,
    /// Where the status document is written, e.g. `/run/simple-bn/ingress.json`.
    pub status: PathBuf,
}

/// The smallest byte ceiling: one largest UDP datagram.
pub const MIN_BYTES_PER_S: u64 = 65535;

/// A per-source ceiling, from the interconnection agreement. A burst of up to
/// one second's allowance is admitted; beyond it datagrams are dropped and
/// counted as `rate_dropped`.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    pub datagrams_per_s: u32,
    pub bytes_per_s: u64,
}

/// One keyless source, as declared at its enrollment (§7.3).
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    /// The keyless source's slot (32 hex).
    pub slot: String,
    /// Local address and port to receive on, e.g. `0.0.0.0:30048`.
    pub listen: String,
    /// The interface name recorded in `via.iface`.
    #[serde(default = "default_interface")]
    pub interface: String,
    /// The only sender accepted: an address, or an address and port.
    pub sender: String,
    /// `asterix:<cat>,<cat>…`; frames carrying any other category are dropped.
    /// Plain `asterix` accepts every category.
    #[serde(default = "default_format")]
    pub format: String,
    /// Publish under `volatile/<slot>/…` (routed, never stored, ADR 1032).
    #[serde(default)]
    pub volatile: bool,
    /// The name the boundary monitor shows for this source; default the slot.
    #[serde(default)]
    pub feed: Option<String>,
    /// Accept only blocks whose first record's I010 carries this SAC.
    #[serde(default)]
    pub sac: Option<u8>,
    /// Accept only blocks whose first record's I010 carries this SIC.
    #[serde(default)]
    pub sic: Option<u8>,
    /// The ceiling; required with `[boundary]`.
    #[serde(default)]
    pub rate: Option<Rate>,
}

fn default_interface() -> String {
    "udp".to_string()
}
fn default_format() -> String {
    "asterix".to_string()
}

/// The declared sender: an address, or an address and one port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender {
    Addr(IpAddr),
    AddrPort(SocketAddr),
}

impl Sender {
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        let s = s.trim();
        if let Ok(sa) = s.parse::<SocketAddr>() {
            return Ok(Sender::AddrPort(sa));
        }
        if let Ok(ip) = s.parse::<IpAddr>() {
            return Ok(Sender::Addr(ip));
        }
        anyhow::bail!("sender {s:?} is neither an address nor address:port")
    }

    /// True when a datagram from `from` is from the declared sender. An
    /// IPv4-mapped IPv6 address compares as its IPv4 form.
    pub fn matches(&self, from: SocketAddr) -> bool {
        let ip = from.ip().to_canonical();
        match self {
            Sender::Addr(a) => a.to_canonical() == ip,
            Sender::AddrPort(sa) => sa.ip().to_canonical() == ip && sa.port() == from.port(),
        }
    }
}

/// A source whose configuration has been checked.
#[derive(Debug, Clone)]
pub struct Source {
    pub slot: String,
    pub feed: String,
    pub listen: SocketAddr,
    pub interface: String,
    pub sender: Sender,
    pub cats: BTreeSet<u8>,
    pub sac: Option<u8>,
    pub sic: Option<u8>,
    pub rate: Option<Rate>,
    pub volatile: bool,
    /// Set by `Config::sources` when the configuration has `[boundary]`: no
    /// sender address, declared or not, is then written to the log.
    pub boundary: bool,
}

impl Source {
    pub fn from_config(c: &SourceConfig) -> anyhow::Result<Self> {
        if !goat_provenance::cert::is_anchor(&c.slot) {
            anyhow::bail!("source slot {:?} is not a 32-hex slot anchor", c.slot);
        }
        let listen = c
            .listen
            .parse::<SocketAddr>()
            .map_err(|e| anyhow::anyhow!("source {}: listen {:?}: {e}", c.slot, c.listen))?;
        let sender =
            Sender::parse(&c.sender).map_err(|e| anyhow::anyhow!("source {}: {e}", c.slot))?;
        let cats = asterix::declared_cats(&c.format)
            .map_err(|e| anyhow::anyhow!("source {}: {e}", c.slot))?;
        if c.interface.trim().is_empty() {
            anyhow::bail!("source {}: interface is empty", c.slot);
        }
        if let Some(r) = c.rate {
            if r.datagrams_per_s == 0 {
                anyhow::bail!("source {}: rate.datagrams_per_s must be above zero", c.slot);
            }
            // The bucket holds one second of bytes; below the largest UDP datagram a large
            // datagram could never pass.
            if r.bytes_per_s < MIN_BYTES_PER_S {
                anyhow::bail!(
                    "source {}: rate.bytes_per_s must be at least {MIN_BYTES_PER_S} (one largest datagram)",
                    c.slot
                );
            }
        }
        Ok(Self {
            slot: c.slot.clone(),
            feed: c.feed.clone().unwrap_or_else(|| c.slot.clone()),
            listen,
            interface: c.interface.clone(),
            sender,
            cats,
            sac: c.sac,
            sic: c.sic,
            rate: c.rate,
            volatile: c.volatile,
            boundary: false,
        })
    }

    /// The key a frame of category `cat` is published on.
    pub fn key_for(&self, cat: u8) -> String {
        self.key_with(&format!("{cat:03}"))
    }

    /// The key expression every frame of this source matches.
    pub fn key_pattern(&self) -> String {
        self.key_with("*")
    }

    fn key_with(&self, cat: &str) -> String {
        let base = format!("{}/stream/asterix/{cat}/raw/v1", self.slot);
        if self.volatile {
            format!("volatile/{base}")
        } else {
            base
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("read {}: {e}", path.display()))?;
        let c: Config =
            toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        Ok(c)
    }

    /// Check every source; refuse an empty list and two sources on one port.
    /// With `[boundary]`, also refuse a wildcard listen address (the adapter
    /// listens on the link's tunnel address only) and a source with no rate.
    pub fn sources(&self) -> anyhow::Result<Vec<Source>> {
        if self.sources.is_empty() {
            anyhow::bail!("no [[source]] declared");
        }
        let mut seen = HashMap::new();
        let mut out = Vec::new();
        for c in &self.sources {
            let s = Source::from_config(c)?;
            if self.boundary.is_some() {
                if s.listen.ip().is_unspecified() {
                    anyhow::bail!(
                        "source {}: on a boundary node listen must be the link's tunnel address, not {}",
                        s.slot,
                        s.listen.ip()
                    );
                }
                if s.rate.is_none() {
                    anyhow::bail!(
                        "source {}: on a boundary node a rate ceiling is required (rate = {{ datagrams_per_s, bytes_per_s }})",
                        s.slot
                    );
                }
            }
            if let Some(other) = seen.insert(s.listen, s.slot.clone()) {
                anyhow::bail!("sources {other} and {} both listen on {}", s.slot, s.listen);
            }
            let mut s = s;
            s.boundary = self.boundary.is_some();
            out.push(s);
        }
        Ok(out)
    }

    pub fn cert_path(&self) -> PathBuf {
        self.context.join("mtls.cert.pem")
    }
    pub fn key_path(&self) -> PathBuf {
        self.context.join("mtls.key.pem")
    }
    pub fn ca_roots_path(&self) -> PathBuf {
        self.context.join("ca-roots.pem")
    }

    /// The router to connect to: the override, else `router_endpoint` from
    /// the context's `profile.toml`.
    pub fn router_endpoint(&self) -> anyhow::Result<String> {
        if let Some(r) = &self.router {
            return Ok(r.clone());
        }
        let p = self.context.join("profile.toml");
        let text = std::fs::read_to_string(&p)
            .map_err(|e| anyhow::anyhow!("read {}: {e}", p.display()))?;
        let v: toml::Value =
            toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
        find_string(&v, "router_endpoint")
            .ok_or_else(|| anyhow::anyhow!("{} has no router_endpoint", p.display()))
    }
}

fn find_string(v: &toml::Value, key: &str) -> Option<String> {
    match v {
        toml::Value::Table(t) => {
            if let Some(toml::Value::String(s)) = t.get(key) {
                return Some(s.clone());
            }
            t.values().find_map(|x| find_string(x, key))
        }
        _ => None,
    }
}

/// One sample ready to publish.
#[derive(Debug)]
pub struct Outgoing {
    pub key: String,
    pub payload: Vec<u8>,
    pub attachment: Vec<u8>,
}

/// Why a datagram was not published.
#[derive(Debug, PartialEq, Eq)]
pub enum Dropped {
    WrongSender(SocketAddr),
    Lint(String),
    OverRate,
    Sign(String),
}

/// A token bucket per source: up to one second's allowance of datagrams and
/// bytes, refilled continuously.
#[derive(Debug, Clone)]
pub struct RateLimit {
    rate: Rate,
    datagrams: f64,
    bytes: f64,
    at: Instant,
}

impl RateLimit {
    pub fn new(rate: Rate, now: Instant) -> Self {
        Self {
            rate,
            datagrams: rate.datagrams_per_s as f64,
            bytes: rate.bytes_per_s as f64,
            at: now,
        }
    }

    /// True when a datagram of `len` bytes fits the ceiling at `now`; it is
    /// then charged. A datagram that does not fit charges nothing.
    pub fn admit(&mut self, now: Instant, len: usize) -> bool {
        let dt = now.saturating_duration_since(self.at).as_secs_f64();
        self.at = now.max(self.at);
        let (dmax, bmax) = (
            self.rate.datagrams_per_s as f64,
            self.rate.bytes_per_s as f64,
        );
        self.datagrams = (self.datagrams + dt * dmax).min(dmax);
        self.bytes = (self.bytes + dt * bmax).min(bmax);
        let len = len as f64;
        if self.datagrams >= 1.0 && self.bytes >= len {
            self.datagrams -= 1.0;
            self.bytes -= len;
            true
        } else {
            false
        }
    }
}

/// Turn one received datagram into the samples to publish.
///
/// The checks run in ADR 1327's order: the declared sender, the format
/// (framing, declared categories, and the declared SAC/SIC), then the rate
/// ceiling. Blocks are grouped by category in order of first appearance; each
/// group is one sample on that category's key. A datagram carrying one
/// category (the usual case) is published as received.
pub fn handle_datagram(
    src: &Source,
    signer: &Signer,
    limit: Option<&mut RateLimit>,
    now: Instant,
    from: SocketAddr,
    data: &[u8],
) -> Result<Vec<Outgoing>, Dropped> {
    if !src.sender.matches(from) {
        return Err(Dropped::WrongSender(from));
    }
    let groups = asterix::lint_and_group(data, &src.cats).map_err(Dropped::Lint)?;
    asterix::check_source_id(data, src.sac, src.sic).map_err(Dropped::Lint)?;
    if let Some(l) = limit {
        if !l.admit(now, data.len()) {
            return Err(Dropped::OverRate);
        }
    }
    let via = Via {
        iface: src.interface.clone(),
        port: src.listen.port(),
        from: from.to_string(),
    };
    groups
        .into_iter()
        .map(|(cat, payload)| {
            let key = src.key_for(cat);
            let prov = sign(
                signer,
                SignedGrade::AdapterAttested,
                &src.slot,
                &key,
                &payload,
                Some(via.clone()),
            )
            .map_err(|e| Dropped::Sign(e.to_string()))?;
            let attachment = attach(None, &prov).map_err(|e| Dropped::Sign(e.to_string()))?;
            Ok(Outgoing {
                key,
                payload,
                attachment,
            })
        })
        .collect()
}

/// Counters for one source. `received` counts every datagram; each one then
/// lands in exactly one of `wrong_sender`, `lint_dropped`, `rate_dropped`, or
/// is signed and its samples counted in `published` or `failed`. The `last_*`
/// fields are Unix times in milliseconds, 0 for never.
#[derive(Default, Debug)]
pub struct Stats {
    pub received: AtomicU64,
    pub published: AtomicU64,
    pub wrong_sender: AtomicU64,
    pub lint_dropped: AtomicU64,
    pub rate_dropped: AtomicU64,
    pub failed: AtomicU64,
    pub bytes_published: AtomicU64,
    pub last_receive_ms: AtomicU64,
    pub last_publish_ms: AtomicU64,
    pub last_fail_ms: AtomicU64,
}

fn note(counter: &AtomicU64) -> u64 {
    counter.fetch_add(1, Ordering::Relaxed) + 1
}

/// Now, as Unix time in milliseconds.
pub fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A sender address as the log may show it: on a boundary node none is
/// written, because the addresses on a link to an outside system are
/// secret-class (design simple-boundary-node.md §2).
pub fn logged_address(src: &Source, from: SocketAddr) -> String {
    if src.boundary {
        "(boundary link, not logged)".to_string()
    } else {
        from.to_string()
    }
}

/// Log the 1st, 2nd, 4th, 8th… occurrence so a flood cannot fill the log.
fn worth_logging(n: u64) -> bool {
    n.is_power_of_two()
}

/// Receive, check, sign and publish for one source until `stop` fires.
pub async fn run_source(
    session: zenoh::Session,
    signer: Arc<Signer>,
    src: Source,
    sock: tokio::net::UdpSocket,
    stats: Arc<Stats>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut publishers: HashMap<String, zenoh::pubsub::Publisher<'static>> = HashMap::new();
    let mut limit = src.rate.map(|r| RateLimit::new(r, Instant::now()));
    let mut buf = vec![0u8; 65535];
    loop {
        let (n, from) = tokio::select! {
            r = sock.recv_from(&mut buf) => r?,
            _ = stop.changed() => return Ok(()),
        };
        note(&stats.received);
        stats.last_receive_ms.store(unix_ms(), Ordering::Relaxed);
        let out = match handle_datagram(
            &src,
            &signer,
            limit.as_mut(),
            Instant::now(),
            from,
            &buf[..n],
        ) {
            Ok(out) => out,
            Err(Dropped::WrongSender(f)) => {
                let c = note(&stats.wrong_sender);
                if worth_logging(c) {
                    tracing::warn!(slot = %src.slot, from = %logged_address(&src, f), count = c, "dropped: not the declared sender");
                }
                continue;
            }
            Err(Dropped::Lint(why)) => {
                let c = note(&stats.lint_dropped);
                if worth_logging(c) {
                    tracing::warn!(slot = %src.slot, len = n, count = c, "dropped, not published: {why}");
                }
                continue;
            }
            Err(Dropped::OverRate) => {
                let c = note(&stats.rate_dropped);
                if worth_logging(c) {
                    tracing::warn!(slot = %src.slot, len = n, count = c, "dropped, not published: over the declared rate");
                }
                continue;
            }
            Err(Dropped::Sign(why)) => {
                note(&stats.failed);
                stats.last_fail_ms.store(unix_ms(), Ordering::Relaxed);
                tracing::error!(slot = %src.slot, "could not sign: {why}");
                continue;
            }
        };
        for o in out {
            if !publishers.contains_key(&o.key) {
                let p = session
                    .declare_publisher(o.key.clone())
                    .await
                    .map_err(|e| anyhow::anyhow!("declare publisher {}: {e}", o.key))?;
                publishers.insert(o.key.clone(), p);
            }
            let p = &publishers[&o.key];
            let len = o.payload.len() as u64;
            match p.put(o.payload).attachment(o.attachment).await {
                Ok(()) => {
                    note(&stats.published);
                    stats.bytes_published.fetch_add(len, Ordering::Relaxed);
                    stats.last_publish_ms.store(unix_ms(), Ordering::Relaxed);
                }
                Err(e) => {
                    let c = note(&stats.failed);
                    stats.last_fail_ms.store(unix_ms(), Ordering::Relaxed);
                    if worth_logging(c) {
                        tracing::error!(key = %o.key, count = c, "publish failed: {e}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_matching() {
        let only_ip = Sender::parse("192.0.2.10").unwrap();
        assert!(only_ip.matches("192.0.2.10:5000".parse().unwrap()));
        assert!(only_ip.matches("[::ffff:192.0.2.10]:5000".parse().unwrap()));
        assert!(!only_ip.matches("192.0.2.11:5000".parse().unwrap()));
        let ip_port = Sender::parse("192.0.2.10:5000").unwrap();
        assert!(ip_port.matches("192.0.2.10:5000".parse().unwrap()));
        assert!(!ip_port.matches("192.0.2.10:5001".parse().unwrap()));
        assert!(Sender::parse("radar.example").is_err());
    }

    #[test]
    fn keys_carry_the_source_slot_and_the_category() {
        let c = SourceConfig {
            slot: "00112233445566778899aabbccddeeff".into(),
            listen: "0.0.0.0:30048".into(),
            interface: "udp".into(),
            sender: "192.0.2.10".into(),
            format: "asterix:034,048".into(),
            ..Default::default()
        };
        let s = Source::from_config(&c).unwrap();
        assert_eq!(
            s.key_for(48),
            "00112233445566778899aabbccddeeff/stream/asterix/048/raw/v1"
        );
        let v = Source::from_config(&SourceConfig {
            volatile: true,
            ..c.clone()
        })
        .unwrap();
        assert_eq!(
            v.key_for(34),
            "volatile/00112233445566778899aabbccddeeff/stream/asterix/034/raw/v1"
        );
        assert!(Source::from_config(&SourceConfig {
            slot: "radar-1".into(),
            ..c
        })
        .is_err());
    }

    #[test]
    fn config_refuses_two_sources_on_one_port() {
        let text = r#"
context = "/etc/goat-ingress/context"
[[source]]
slot = "00112233445566778899aabbccddeeff"
listen = "0.0.0.0:30048"
sender = "192.0.2.10"
[[source]]
slot = "ffeeddccbbaa99887766554433221100"
listen = "0.0.0.0:30048"
sender = "192.0.2.11"
"#;
        let c: Config = toml::from_str(text).unwrap();
        assert!(c.sources().unwrap_err().to_string().contains("both listen"));
    }

    const BOUNDARY: &str = r#"
context = "/etc/goat-ingress/context"
[boundary]
node = "zagros-sbn"
label = "console"
encryption = "wireguard"
status = "/run/simple-bn/ingress.json"
"#;

    #[test]
    fn a_boundary_node_refuses_a_wildcard_listen_address() {
        let text = format!(
            "{BOUNDARY}[[source]]\nslot = \"00112233445566778899aabbccddeeff\"\nlisten = \"0.0.0.0:30048\"\nsender = \"198.51.100.1\"\nrate = {{ datagrams_per_s = 50, bytes_per_s = 65536 }}\n"
        );
        let c: Config = toml::from_str(&text).unwrap();
        assert!(c
            .sources()
            .unwrap_err()
            .to_string()
            .contains("tunnel address"));
    }

    #[test]
    fn a_boundary_node_refuses_a_source_without_a_rate() {
        let text = format!(
            "{BOUNDARY}[[source]]\nslot = \"00112233445566778899aabbccddeeff\"\nlisten = \"198.51.100.2:30048\"\nsender = \"198.51.100.1\"\n"
        );
        let c: Config = toml::from_str(&text).unwrap();
        assert!(c
            .sources()
            .unwrap_err()
            .to_string()
            .contains("rate ceiling"));
        let ok = format!("{text}rate = {{ datagrams_per_s = 50, bytes_per_s = 65536 }}\n");
        let c: Config = toml::from_str(&ok).unwrap();
        let s = c.sources().unwrap();
        assert_eq!(
            s[0].rate,
            Some(Rate {
                datagrams_per_s: 50,
                bytes_per_s: 65536
            })
        );
    }

    #[test]
    fn a_boundary_node_logs_no_sender_address() {
        let text = format!(
            "{BOUNDARY}[[source]]\nslot = \"00112233445566778899aabbccddeeff\"\nlisten = \"198.51.100.2:30048\"\nsender = \"198.51.100.1\"\nrate = {{ datagrams_per_s = 50, bytes_per_s = 65536 }}\n"
        );
        let c: Config = toml::from_str(&text).unwrap();
        let s = &c.sources().unwrap()[0];
        let stranger: SocketAddr = "198.51.100.9:4000".parse().unwrap();
        assert!(!logged_address(s, stranger).contains("198.51.100"));
        let plain = Source::from_config(&c.sources[0]).unwrap();
        assert_eq!(logged_address(&plain, stranger), "198.51.100.9:4000");
    }

    #[test]
    fn without_a_boundary_a_wildcard_and_no_rate_stay_allowed() {
        let text = "context = \"/c\"\n[[source]]\nslot = \"00112233445566778899aabbccddeeff\"\nlisten = \"0.0.0.0:30048\"\nsender = \"192.0.2.10\"\n";
        let c: Config = toml::from_str(text).unwrap();
        assert!(c.sources().is_ok());
    }

    #[test]
    fn a_byte_ceiling_below_one_largest_datagram_is_refused() {
        let c = SourceConfig {
            slot: "00112233445566778899aabbccddeeff".into(),
            listen: "198.51.100.2:30048".into(),
            interface: "udp".into(),
            sender: "198.51.100.1".into(),
            format: "asterix".into(),
            rate: Some(Rate {
                datagrams_per_s: 50,
                bytes_per_s: MIN_BYTES_PER_S - 1,
            }),
            ..Default::default()
        };
        assert!(Source::from_config(&c)
            .unwrap_err()
            .to_string()
            .contains("at least 65535"));
    }

    #[test]
    fn a_zero_rate_is_refused() {
        let c = SourceConfig {
            slot: "00112233445566778899aabbccddeeff".into(),
            listen: "198.51.100.2:30048".into(),
            interface: "udp".into(),
            sender: "198.51.100.1".into(),
            format: "asterix".into(),
            rate: Some(Rate {
                datagrams_per_s: 0,
                bytes_per_s: 1,
            }),
            ..Default::default()
        };
        assert!(Source::from_config(&c).is_err());
    }

    #[test]
    fn the_rate_limit_admits_one_seconds_allowance_then_refills() {
        let t0 = Instant::now();
        let mut l = RateLimit::new(
            Rate {
                datagrams_per_s: 3,
                bytes_per_s: 1000,
            },
            t0,
        );
        assert!(l.admit(t0, 10));
        assert!(l.admit(t0, 10));
        assert!(l.admit(t0, 10));
        assert!(
            !l.admit(t0, 10),
            "a fourth datagram in the same instant is over the ceiling"
        );
        let later = t0 + std::time::Duration::from_millis(400);
        assert!(
            l.admit(later, 10),
            "400 ms refills one datagram of three per second"
        );
        assert!(!l.admit(later, 10));
        // Bytes bind too: 1000 bytes per second, 900 used, a 200-byte datagram waits.
        let mut b = RateLimit::new(
            Rate {
                datagrams_per_s: 100,
                bytes_per_s: 1000,
            },
            t0,
        );
        assert!(b.admit(t0, 900));
        assert!(!b.admit(t0, 200));
        assert!(b.admit(t0 + std::time::Duration::from_millis(100), 200));
    }

    #[test]
    fn router_comes_from_the_context_profile() {
        let dir = std::env::temp_dir().join(format!("goat-ingress-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("profile.toml"),
            "[zenoh]\nrouter_endpoint = \"tls/203.0.113.5:7447\"\n",
        )
        .unwrap();
        let c = Config {
            context: dir.clone(),
            router: None,
            boundary: None,
            sources: vec![],
        };
        assert_eq!(c.router_endpoint().unwrap(), "tls/203.0.113.5:7447");
        let o = Config {
            router: Some("tls/198.51.100.1:7447".into()),
            ..c
        };
        assert_eq!(o.router_endpoint().unwrap(), "tls/198.51.100.1:7447");
        let _ = std::fs::remove_dir_all(dir);
    }
}
