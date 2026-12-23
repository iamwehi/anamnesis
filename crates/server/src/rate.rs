//! Rate limits. Per address: in memory, for each instance. Per account: in the database.
use crate::{
    auth::Caller,
    error::{AppError, AppResult},
    state::AppState,
    util::now_ms,
};
use axum::{
    extract::{ConnectInfo, Request, State},
    middleware::Next,
    response::Response,
};
use std::{
    collections::HashMap,
    hash::Hash,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Class {
    SignIn,
    PairingCreate,
    PairingPoll,
    Attestation,
}

/// Buckets in one generation. Two generations take about 10 MB.
const GENERATION: usize = 50_000;
/// After a minute a bucket is full again, so forgetting it changes nothing.
const FULL_AFTER: Duration = Duration::from_secs(60);
/// An IPv6 customer can own a /48, with 65,536 networks of size /64. Some providers share one
/// between customers, so it gets more than a single client.
const WIDE_NETWORK_FACTOR: u32 = 10;

#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    last: Instant,
}
impl Bucket {
    /// `Err` holds the seconds to wait.
    fn refill(&mut self, per_minute: u32, now: Instant) -> Result<(), u64> {
        let capacity = f64::from(per_minute);
        let per_second = capacity / 60.0;
        let passed = now.duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + passed * per_second).min(capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            return Ok(());
        }
        let wait = (1.0 - self.tokens) / per_second.max(f64::MIN_POSITIVE);
        Err(wait.ceil().min(60.0) as u64)
    }
}

/// Old buckets are dropped a whole generation at a time, so no request ever scans them all.
struct Buckets<K> {
    young: HashMap<K, Bucket>,
    old: HashMap<K, Bucket>,
    since: Instant,
}
impl<K: Eq + Hash> Buckets<K> {
    /// The key's bucket, moved to the young generation. A new one is full.
    fn get(&mut self, key: K, per_minute: u32, now: Instant) -> &mut Bucket {
        let old = self.old.remove(&key);
        self.young.entry(key).or_insert(old.unwrap_or(Bucket {
            tokens: f64::from(per_minute),
            last: now,
        }))
    }
    /// Starts a new generation when it is time. Returns the one to forget: when many new clients
    /// come at once, the least recently seen are forgotten early, and nobody is refused for it.
    fn turn(&mut self, now: Instant) -> Option<HashMap<K, Bucket>> {
        if self.young.len() < GENERATION && now.duration_since(self.since) < FULL_AFTER {
            return None;
        }
        self.since = now;
        let young = std::mem::take(&mut self.young);
        Some(std::mem::replace(&mut self.old, young))
    }
}

/// Token buckets that hold one minute's allowance.
pub struct RateLimiter<K>(Mutex<Buckets<K>>);
impl<K> Default for RateLimiter<K> {
    fn default() -> Self {
        Self(Mutex::new(Buckets {
            young: HashMap::new(),
            old: HashMap::new(),
            since: Instant::now(),
        }))
    }
}
impl<K: Eq + Hash> RateLimiter<K> {
    pub fn take(&self, key: K, per_minute: u32, now: Instant) -> Result<(), u64> {
        self.take_within(key, None, per_minute, now)
    }
    /// Also counts against a wider group. A request that is refused costs the group nothing:
    /// otherwise one refused client could go on and use up its neighbours' share.
    fn take_within(
        &self,
        key: K,
        wide: Option<K>,
        per_minute: u32,
        now: Instant,
    ) -> Result<(), u64> {
        let mut buckets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let forgotten = buckets.turn(now);
        let result = (|| {
            let wide_limit = per_minute.saturating_mul(WIDE_NETWORK_FACTOR);
            let mut wide_left = None;
            if let Some(wide) = &wide {
                // Looked at first, so that a refused network adds no buckets.
                let bucket = buckets.young.get(wide).or_else(|| buckets.old.get(wide));
                let mut bucket = bucket.copied().unwrap_or(Bucket {
                    tokens: f64::from(wide_limit),
                    last: now,
                });
                bucket.refill(wide_limit, now)?;
                wide_left = Some(bucket.tokens - 1.0);
            }
            let bucket = buckets.get(key, per_minute, now);
            bucket.refill(per_minute, now)?;
            bucket.tokens -= 1.0;
            if let (Some(wide), Some(tokens)) = (wide, wide_left) {
                *buckets.get(wide, wide_limit, now) = Bucket { tokens, last: now };
            }
            Ok(())
        })();
        drop(buckets);
        // Freed without the lock.
        drop(forgotten);
        result
    }
}

/// An address or an IPv6 network, with its prefix length.
type Network = (Class, IpAddr, u8);
pub type AddressLimiter = RateLimiter<Network>;

/// An IPv6 client usually owns a /64, so that is one client. The second value is its /48.
fn networks(class: Class, ip: IpAddr) -> (Network, Option<Network>) {
    let IpAddr::V6(v6) = ip else {
        return ((class, ip, 32), None);
    };
    let cut = |bits: u8| {
        let mut segments = v6.segments();
        segments[usize::from(bits / 16)..].fill(0);
        (class, IpAddr::from(segments), bits)
    };
    (cut(64), Some(cut(48)))
}

/// Middleware state: `from_fn_with_state((state, class), limit)`.
pub async fn limit(
    State((state, class)): State<(AppState, Class)>,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let limits = &state.config.limits;
    let per_minute = match class {
        Class::SignIn => limits.sign_in,
        Class::PairingCreate => limits.pairing_create,
        Class::PairingPoll => limits.pairing_poll,
        Class::Attestation => limits.attestation,
    };
    let ip = client_ip(&request, state.config.trusted_proxies);
    let (client, wide) = networks(class, ip);
    state
        .rates
        .take_within(client, wide, per_minute, Instant::now())
        .map_err(AppError::rate_limited)?;
    Ok(next.run(request).await)
}

fn client_ip(request: &Request, trusted_proxies: usize) -> IpAddr {
    let socket = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |info| info.0.ip());
    let forwarded = trusted_proxies.checked_sub(1).and_then(|skip| {
        // Only the last entries were written by our own proxies; the client can invent the rest.
        let entries: Vec<&str> = request
            .headers()
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .collect();
        entries.iter().rev().nth(skip)?.trim().parse().ok()
    });
    forwarded.unwrap_or(socket).to_canonical()
}

/// Counts one use in the current window for an account, across all instances.
pub async fn count_use(
    state: &AppState,
    caller: &Caller,
    kind: &'static str,
    window: i64,
    limit: u32,
) -> AppResult<()> {
    // Under the account lock: a frozen account uses nothing.
    let (_slot, mut tx, _) = caller.write(state).await?;
    let now = now_ms();
    let start = now - now.rem_euclid(window);
    let counted: Option<(i64,)> = sqlx::query_as(
        "INSERT INTO usage (account, kind, window_start, count) SELECT $1, $2, $3, 1 WHERE $4 > 0
         ON CONFLICT (account, kind, window_start) DO UPDATE SET count = usage.count + 1 WHERE usage.count < $4
         RETURNING count",
    )
    .bind(&caller.account)
    .bind(kind)
    .bind(start)
    .bind(i64::from(limit))
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    match counted {
        Some(_) => Ok(()),
        None => Err(AppError::rate_limited(
            ((start + window - now) / 1000).unsigned_abs(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(limiter: &AddressLimiter, ip: &str, now: Instant) -> Result<(), u64> {
        let (client, wide) = networks(Class::SignIn, ip.parse().unwrap());
        limiter.take_within(client, wide, 6, now)
    }

    #[test]
    fn a_bucket_empties_and_refills() {
        let limiter = AddressLimiter::default();
        let start = Instant::now();
        for _ in 0..6 {
            take(&limiter, "192.0.2.1", start).unwrap();
        }
        assert_eq!(take(&limiter, "192.0.2.1", start), Err(10));
        let (other_class, _) = networks(Class::PairingPoll, "192.0.2.1".parse().unwrap());
        assert!(limiter.take(other_class, 6, start).is_ok());
        assert!(take(&limiter, "192.0.2.2", start).is_ok());
        let later = start + Duration::from_secs(11);
        assert!(take(&limiter, "192.0.2.1", later).is_ok());
        assert!(take(&limiter, "192.0.2.1", later).is_err());
    }

    #[test]
    fn a_new_generation_does_not_forgive_early() {
        let limiter = AddressLimiter::default();
        let start = Instant::now();
        // The generation turns after 60 s. This client was busy just before.
        let busy = start + Duration::from_secs(59);
        for _ in 0..6 {
            take(&limiter, "192.0.2.1", busy).unwrap();
        }
        assert!(take(&limiter, "192.0.2.1", start + Duration::from_secs(61)).is_err());
    }

    #[test]
    fn a_flood_of_addresses_does_not_lock_out_new_visitors() {
        let limiter = AddressLimiter::default();
        let now = Instant::now();
        for n in 0..(3 * GENERATION as u32) {
            let ip = IpAddr::from(Ipv4Addr::from(0x0a00_0000 + n)).to_string();
            take(&limiter, &ip, now).unwrap();
        }
        assert!(take(&limiter, "192.0.2.1", now).is_ok());
        let buckets = limiter.0.lock().unwrap();
        assert!(buckets.young.len() + buckets.old.len() <= 2 * GENERATION);
    }

    #[test]
    fn an_ipv6_site_is_limited_as_a_whole() {
        let limiter = AddressLimiter::default();
        let now = Instant::now();
        // One /64 is one client.
        for host in 0..6 {
            take(&limiter, &format!("2001:db8:1:1::{host}"), now).unwrap();
        }
        // Being refused does not use up the site's share of 60.
        for host in 0..500 {
            assert!(take(&limiter, &format!("2001:db8:1:1::{host}"), now).is_err());
        }
        for network in 0x100..0x136 {
            take(&limiter, &format!("2001:db8:1:{network:x}::1"), now).unwrap();
        }
        let before = limiter.0.lock().unwrap().young.len();
        for network in 0x200..0x400 {
            assert!(take(&limiter, &format!("2001:db8:1:{network:x}::1"), now).is_err());
        }
        assert_eq!(limiter.0.lock().unwrap().young.len(), before);
        assert!(take(&limiter, "2001:db8:2::1", now).is_ok());
    }

    #[test]
    fn a_client_cannot_choose_its_address() {
        let mut request = Request::new(axum::body::Body::empty());
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 1))));
        request
            .headers_mut()
            .insert("x-forwarded-for", "1.1.1.1, 203.0.113.9".parse().unwrap());
        assert_eq!(client_ip(&request, 0), IpAddr::from([10, 0, 0, 1]));
        assert_eq!(client_ip(&request, 1), IpAddr::from([203, 0, 113, 9]));
        // Fewer entries than proxies: fall back to the socket.
        assert_eq!(client_ip(&request, 3), IpAddr::from([10, 0, 0, 1]));
        request
            .headers_mut()
            .insert("x-forwarded-for", "2001:db8:1:2:3:4:5:6".parse().unwrap());
        assert_eq!(
            client_ip(&request, 1),
            "2001:db8:1:2:3:4:5:6".parse::<IpAddr>().unwrap()
        );
    }
}
