use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rune_script::runtime::{Object, VmError, VmResult};
use rune_script::{ContextError, Module};
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::DefaultConnector;

use crate::host::context::{obj_with_ctx, rune_obj};

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;
const HTTP_TIMEOUT_SECS: u64 = 8;
const ERROR_RETRY_BACKOFF: Duration = Duration::from_secs(8);
const INFLIGHT_STALE_TIMEOUT: Duration = Duration::from_secs(12);
const NET_WORKER_THREADS: usize = 2;

type FetchFn = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

pub fn is_ssrf_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(
            || v6.is_loopback() || v6.is_unspecified() || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
            is_blocked_v4,
        ),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast()
        || ip.is_broadcast() || o[0] == 0 || (o[0] == 100 && (64..=127).contains(&o[1]))
        || (o[0] == 192 && o[1] == 0 && (o[2] == 0 || o[2] == 2))
}

fn resolve_env_proxy_authority() -> Option<(String, u16)> {
    for var in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        let Ok(val) = std::env::var(var) else { continue; };
        let t = val.trim();
        if t.is_empty() { continue; }
        let ws = if t.contains("://") { t.into() } else { format!("http://{t}") };
        if let Ok(uri) = ws.parse::<Uri>() && let Some(auth) = uri.authority() {
            let host = auth.host().trim_matches(['[', ']']).to_ascii_lowercase();
            if !host.is_empty() {
                let port = auth.port_u16().unwrap_or(match uri.scheme_str() { Some("https") => 443, Some("socks5" | "socks5h") => 1080, _ => 80 });
                return Some((host, port));
            }
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
pub struct SsrfSafeResolver { proxy_authority: Option<(String, u16)> }

impl SsrfSafeResolver {
    pub fn from_env() -> Self { Self { proxy_authority: resolve_env_proxy_authority() } }
    fn is_configured_proxy(&self, uri: &Uri) -> bool {
        let (Some((ph, pp)), Some(auth)) = (&self.proxy_authority, uri.authority()) else { return false; };
        let host = auth.host().trim_matches(['[', ']']).to_ascii_lowercase();
        let port = auth.port_u16().unwrap_or(if uri.scheme_str() == Some("https") { 443 } else { 80 });
        host == *ph && port == *pp
    }
}

impl Resolver for SsrfSafeResolver {
    fn resolve(&self, uri: &Uri, config: &Config, _: ureq::unversioned::transport::NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let (Some(scheme), Some(authority)) = (uri.scheme(), uri.authority()) else { return Err(ureq::Error::HostNotFound); };
        let allow_proxy = self.is_configured_proxy(uri) && matches!(scheme.as_str(), "http" | "https");
        if !allow_proxy && scheme.as_str() != "https" { return Err(ureq::Error::HostNotFound); }
        let Some(host_port) = DefaultResolver::host_and_port(scheme, authority) else { return Err(ureq::Error::HostNotFound); };
        let addrs: Vec<SocketAddr> = host_port.to_socket_addrs()?.collect();
        if addrs.is_empty() || (!allow_proxy && addrs.iter().any(|a| is_ssrf_blocked_ip(a.ip()))) { return Err(ureq::Error::HostNotFound); }
        let mut out = self.empty();
        for addr in config.ip_family().keep_wanted(addrs.into_iter()) { if out.len() < 16 { out.push(addr); } }
        if out.is_empty() { Err(ureq::Error::HostNotFound) } else { Ok(out) }
    }
}

#[derive(Clone, Debug)]
struct SwrEntry { body_json: Option<Arc<str>>, fetched_at: Instant, retry_not_before: Option<Instant>, last_error: Option<String> }

#[derive(Default)]
struct SwrCore { cache: HashMap<String, SwrEntry>, lru: VecDeque<String>, in_flight: HashMap<String, (Instant, Vec<u64>)> }

impl SwrCore {
    fn insert_entry(&mut self, url: String, entry: SwrEntry) {
        if !self.cache.contains_key(&url) {
            while self.cache.len() >= MAX_CACHE_ENTRIES {
                let Some(ev) = self.lru.pop_front() else { break; };
                self.cache.remove(&ev);
            }
            self.lru.push_back(url.clone());
        }
        self.cache.insert(url, entry);
    }
}

struct FetchJob { url: String }

pub struct SwrNetService {
    core: Arc<Mutex<SwrCore>>,
    tx: Mutex<Option<mpsc::SyncSender<FetchJob>>>,
    live: AtomicBool,
    shutdown: Arc<AtomicBool>,
    join_handles: Mutex<Vec<JoinHandle<()>>>,
}

impl Default for SwrNetService { fn default() -> Self { Self::new_headless() } }

impl SwrNetService {
    pub fn new_headless() -> Self {
        Self { core: Arc::new(Mutex::new(SwrCore::default())), tx: Mutex::new(None), live: AtomicBool::new(false), shutdown: Arc::new(AtomicBool::new(false)), join_handles: Mutex::new(Vec::new()) }
    }

    pub fn start(on_complete: Arc<dyn Fn(u64) + Send + Sync>) -> Self {
        Self::start_with_fetcher(on_complete, Arc::new(|url| execute_https_json_fetch(shared_ssrf_safe_agent(), url)))
    }

    pub(crate) fn start_with_fetcher(on_complete: Arc<dyn Fn(u64) + Send + Sync>, fetcher: FetchFn) -> Self {
        let (core, shutdown) = (Arc::new(Mutex::new(SwrCore::default())), Arc::new(AtomicBool::new(false)));
        let (tx, rx) = mpsc::sync_channel::<FetchJob>(64);
        let shared_rx = Arc::new(Mutex::new(rx));
        let mut handles = Vec::with_capacity(NET_WORKER_THREADS);
        for idx in 0..NET_WORKER_THREADS {
            let (rx_w, core_w, stop_w, done_w, fetch_w) = (Arc::clone(&shared_rx), Arc::clone(&core), Arc::clone(&shutdown), Arc::clone(&on_complete), Arc::clone(&fetcher));
            if let Ok(h) = thread::Builder::new().name(format!("widget-net-io-{idx}")).spawn(move || run_net_worker(rx_w, stop_w, core_w, done_w, fetch_w)) {
                handles.push(h);
            }
        }
        Self { core, tx: Mutex::new(Some(tx)), live: AtomicBool::new(true), shutdown, join_handles: Mutex::new(handles) }
    }

    #[inline]
    pub fn is_live(&self) -> bool { self.live.load(Ordering::Acquire) && !self.shutdown.load(Ordering::Acquire) }

    pub fn seed_cache_entry(&self, url: &str, json_body: &str, age_secs: u64) {
        if let Ok(mut guard) = self.core.lock() {
            let fetched_at = Instant::now().checked_sub(Duration::from_secs(age_secs)).unwrap_or_else(Instant::now);
            guard.insert_entry(url.into(), SwrEntry { body_json: Some(Arc::from(json_body)), fetched_at, retry_not_before: None, last_error: None });
        }
    }

    pub fn get_json_cached(&self, url: &str, ttl_secs: u64, allow_domains: &[String]) -> (String, Option<String>, Option<String>) {
        let (st, body, _, err) = self.get_json_for_instance_arc(0, url, ttl_secs, allow_domains);
        (st.into(), body.map(|b| b.to_string()), err)
    }

    pub fn get_json_for_instance(&self, instance_id: u64, url: &str, ttl_secs: u64, allow_domains: &[String]) -> (String, Option<String>, Option<String>) {
        let (st, body, _, err) = self.get_json_for_instance_arc(instance_id, url, ttl_secs, allow_domains);
        (st.into(), body.map(|b| b.to_string()), err)
    }

    pub(crate) fn get_json_for_instance_arc(&self, instance_id: u64, url: &str, ttl_secs: u64, allow_domains: &[String]) -> (&'static str, Option<Arc<str>>, Option<Instant>, Option<String>) {
        if let Err(reason) = validate_fetch_url(url, allow_domains) { return ("error", None, None, Some(reason)); }
        let (ttl, now) = (Duration::from_secs(ttl_secs.max(5)), Instant::now());
        let tx_opt = if self.is_live() { self.tx.lock().ok().and_then(|g| g.clone()) } else { None };
        let Ok(mut guard) = self.core.lock() else { return ("error", None, None, Some("network lock poisoned".into())); };
        enum Lookup { Fresh(Arc<str>, Instant, Option<String>), Stale(Arc<str>, Instant, Option<String>, bool), Err(Option<String>, bool), Cold }
        let act = match guard.cache.get(url) {
            Some(e) => {
                let backoff = e.retry_not_before.is_some_and(|u| now < u);
                match &e.body_json {
                    Some(b) if now.duration_since(e.fetched_at) <= ttl => Lookup::Fresh(Arc::clone(b), e.fetched_at, e.last_error.clone()),
                    Some(b) => Lookup::Stale(Arc::clone(b), e.fetched_at, e.last_error.clone(), !backoff),
                    None => Lookup::Err(e.last_error.clone(), !backoff),
                }
            }
            None => Lookup::Cold,
        };
        let enqueue = |g: &mut SwrCore| -> bool {
            let Some(tx) = &tx_opt else { return true; };
            if let Some((st, waiters)) = g.in_flight.get_mut(url) && st.elapsed() < INFLIGHT_STALE_TIMEOUT {
                if instance_id != 0 && !waiters.contains(&instance_id) { waiters.push(instance_id); }
                return true;
            }
            g.in_flight.insert(url.into(), (now, if instance_id != 0 { vec![instance_id] } else { Vec::new() }));
            tx.try_send(FetchJob { url: url.into() }).inspect_err(|_| { g.in_flight.remove(url); }).is_ok()
        };
        match act {
            Lookup::Fresh(b, ts, e) => ("fresh", Some(b), Some(ts), e),
            Lookup::Stale(b, ts, e, ref_n) => { if ref_n { let _ = enqueue(&mut guard); } ("stale", Some(b), Some(ts), e) }
            Lookup::Err(e, ref_n) => { if ref_n { let _ = enqueue(&mut guard); } ("error", None, None, e) }
            Lookup::Cold => if enqueue(&mut guard) { ("loading", None, None, None) } else { ("error", None, None, Some("network request queue full".into())) },
        }
    }

    pub fn shutdown(&self) {
        self.live.store(false, Ordering::Release);
        self.shutdown.store(true, Ordering::Release);
        if let Ok(mut tx) = self.tx.lock() { let _ = tx.take(); }
        if let Ok(mut hs) = self.join_handles.lock() { hs.clear(); }
    }
}

impl Drop for SwrNetService { fn drop(&mut self) { self.shutdown(); } }

pub fn validate_fetch_url(raw_url: &str, allow_domains: &[String]) -> Result<(), String> {
    let trimmed = raw_url.trim();
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let auth_end = rest.bytes().position(|b| matches!(b, b'/' | b'?' | b'#')).unwrap_or(rest.len());
        let auth = &rest[..auth_end];
        let b = auth.as_bytes();
        if !b.is_empty()
            && !b[0].is_ascii_digit()
            && b.iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
            && auth != "localhost"
        {
            return if allow_domains.iter().any(|a| a == auth) { Ok(()) } else { Err(format!("domain `{auth}` not in manifest.allow_domains")) };
        }
    }
    let uri: Uri = trimmed.parse().map_err(|_| format!("invalid URI `{raw_url}`"))?;
    if !uri.scheme_str().is_some_and(|s| s.eq_ignore_ascii_case("https")) { return Err("only https:// URLs are allowed".into()); }
    let Some(host) = uri.host() else { return Err("URL missing host".into()); };
    let lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if lower.parse::<IpAddr>().is_ok() || lower == "localhost" { return Err(format!("raw IP or localhost forbidden: `{lower}`")); }
    if !allow_domains.iter().any(|a| a == &lower) { return Err(format!("domain `{lower}` not in manifest.allow_domains")); }
    Ok(())
}

pub(crate) fn shared_ssrf_safe_agent() -> &'static ureq::Agent {
    static SHARED_AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    SHARED_AGENT.get_or_init(build_ssrf_safe_agent)
}

pub(crate) fn build_ssrf_safe_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    let cfg = Config::builder().https_only(true).tls_config(tls).max_redirects(0).timeout_global(Some(Duration::from_secs(HTTP_TIMEOUT_SECS))).build();
    ureq::Agent::with_parts(cfg, DefaultConnector::default(), SsrfSafeResolver::from_env())
}

fn run_net_worker(rx: Arc<Mutex<mpsc::Receiver<FetchJob>>>, shutdown: Arc<AtomicBool>, core: Arc<Mutex<SwrCore>>, on_complete: Arc<dyn Fn(u64) + Send + Sync>, fetcher: FetchFn) {
    while !shutdown.load(Ordering::Acquire) {
        let Some(Ok(job)) = rx.lock().ok().map(|g| g.recv()) else { break; };
        if shutdown.load(Ordering::Acquire) { break; }
        let outcome = fetcher(&job.url);
        let (now, mut waiters) = (Instant::now(), Vec::new());
        if let Ok(mut guard) = core.lock() {
            match outcome {
                Ok(body) => guard.insert_entry(job.url.clone(), SwrEntry { body_json: Some(Arc::from(body)), fetched_at: now, retry_not_before: None, last_error: None }),
                Err(err) => {
                    let retry = Some(now + ERROR_RETRY_BACKOFF);
                    if let Some(ex) = guard.cache.get_mut(&job.url) { ex.retry_not_before = retry; ex.last_error = Some(err); }
                    else { guard.insert_entry(job.url.clone(), SwrEntry { body_json: None, fetched_at: now, retry_not_before: retry, last_error: Some(err) }); }
                }
            }
            if let Some((_, reg)) = guard.in_flight.remove(&job.url) { waiters = reg; }
        }
        if !shutdown.load(Ordering::Acquire) { for id in waiters { on_complete(id); } }
    }
}

pub(crate) fn execute_https_json_fetch(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    if resolve_env_proxy_authority().is_some()
        && let Ok(uri) = url.trim().parse::<Uri>() && let Some(host) = uri.host()
        && let Ok(addrs) = (host.trim_matches(['[', ']']), uri.port_u16().unwrap_or(443)).to_socket_addrs()
        && addrs.into_iter().any(|a| is_ssrf_blocked_ip(a.ip()))
    {
        return Err("target resolves to blocked local/private IP".into());
    }
    let resp = agent.get(url).call().map_err(|e| format!("HTTPS fetch error: {e}"))?;
    let mut reader = resp.into_body().into_reader().take((MAX_RESPONSE_BYTES + 1) as u64);
    let mut buf = Vec::with_capacity(8192);
    reader.read_to_end(&mut buf).map_err(|e| format!("response read error: {e}"))?;
    if buf.len() > MAX_RESPONSE_BYTES { return Err(format!("response exceeded {MAX_RESPONSE_BYTES} byte limit")); }
    let text = String::from_utf8(buf).map_err(|_| "response was not UTF-8".to_string())?;
    serde_json::from_str::<serde_json::Value>(&text).map_err(|e| format!("invalid JSON payload: {e}"))?;
    Ok(text)
}

pub fn install_net_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["net"])?;
    m.function("get_json_cached", |url: &str, ttl_secs: i64| -> VmResult<Object> {
        obj_with_ctx(|h| {
            h.require_permission("net.http").map_err(VmError::panic)?;
            let (st, body, err) = h.net_service.get_json_for_instance(h.instance_id, url, ttl_secs.max(5) as u64, &h.manifest.allow_domains);
            rune_obj!("status" => st.as_str(), "data_json" => body.as_deref().unwrap_or(""), "error" => err.as_deref().unwrap_or(""))
        })
    }).build()?;
    ctx.install(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn swr_error_never_pollutes_fresh_and_multi_instance_waiters_all_wake() {
        let (woke_ids, calls) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicUsize::new(0)));
        let (woke_cb, calls_f) = (Arc::clone(&woke_ids), Arc::clone(&calls));
        let svc = SwrNetService::start_with_fetcher(
            Arc::new(move |id| woke_cb.lock().unwrap().push(id)),
            Arc::new(move |url| {
                calls_f.fetch_add(1, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(35));
                if url.contains("fail") { Err("simulated network outage".into()) } else { Ok(r#"{"temp":21}"#.into()) }
            }),
        );
        let (allow, fail_url, ok_url) = (vec!["api.open-meteo.com".into()], "https://api.open-meteo.com/v1/fail", "https://api.open-meteo.com/v1/forecast");
        assert_eq!(svc.get_json_for_instance(11, fail_url, 60, &allow).0, "loading");
        thread::sleep(Duration::from_millis(90));
        let (st_err, body_err, err_msg) = svc.get_json_for_instance(11, fail_url, 60, &allow);
        assert_eq!((st_err.as_str(), body_err.is_none(), calls.load(Ordering::SeqCst)), ("error", true, 1));
        assert!(err_msg.as_deref().unwrap_or("").contains("simulated network outage"));

        woke_ids.lock().unwrap().clear();
        assert_eq!(svc.get_json_for_instance(101, ok_url, 60, &allow).0, "loading");
        assert_eq!(svc.get_json_for_instance(202, ok_url, 60, &allow).0, "loading");
        thread::sleep(Duration::from_millis(90));
        let woken = woke_ids.lock().unwrap().clone();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(woken.contains(&101) && woken.contains(&202), "woken={woken:?}");
        let (s_fresh, body_fresh, _) = svc.get_json_for_instance(101, ok_url, 60, &allow);
        assert_eq!((s_fresh.as_str(), body_fresh.as_deref()), ("fresh", Some(r#"{"temp":21}"#)));
        assert!(validate_fetch_url("https://[::1]/test", &allow).is_err());
        svc.shutdown();
    }
}
