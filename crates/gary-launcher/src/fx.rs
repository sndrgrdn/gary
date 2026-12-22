//! Cached ECB currency exchange rates fetched via Frankfurter and persisted atomically.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use serde::{Deserialize, Serialize};

use crate::frecency::write_json_atomic;

/// Duration in seconds after which cached exchange rates are considered stale (12 hours).
pub const FX_STALE_SECS: u64 = 43_200;

const FRANKFURTER_URL: &str = "https://api.frankfurter.dev/v1/latest?base=EUR";
const CURL_BIN: &str = "/usr/bin/curl";

/// EUR-based currency exchange rates (`EUR` is implicitly `1.0`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FxRates {
    pub rates: BTreeMap<String, f64>,
    pub updated_unix: u64,
}

#[derive(Deserialize)]
struct FrankfurterResponse {
    #[serde(default)]
    base: Option<String>,
    rates: BTreeMap<String, f64>,
}

impl FxRates {
    /// Converts `amount` from currency code `from` to `to`, returning `None` for unknown codes
    /// or non-finite/non-positive rates.
    #[must_use]
    pub fn convert(&self, amount: f64, from: &str, to: &str) -> Option<f64> {
        if !amount.is_finite() {
            return None;
        }
        let from_rate = self.rate_for(from)?;
        let to_rate = self.rate_for(to)?;
        if from.eq_ignore_ascii_case(to) {
            return Some(amount);
        }
        let out = (amount / from_rate) * to_rate;
        out.is_finite().then_some(out)
    }

    /// Returns the EUR-based rate for a 3-letter ASCII currency code (`EUR` is `1.0`).
    #[must_use]
    pub fn rate_for(&self, code: &str) -> Option<f64> {
        let upper = normalize_code_bytes(code)?;
        let key = std::str::from_utf8(&upper).ok()?;
        if key == "EUR" {
            return Some(1.0);
        }
        let rate = *self.rates.get(key)?;
        (rate.is_finite() && rate > 0.0).then_some(rate)
    }

    /// Parses a Frankfurter `/v1/latest?base=EUR` JSON payload into validated [`FxRates`].
    pub fn parse_frankfurter_json(raw: &str, now_unix: u64) -> Result<Self, String> {
        let parsed: FrankfurterResponse =
            serde_json::from_str(raw).map_err(|e| format!("invalid fx json: {e}"))?;
        if let Some(base) = parsed.base.as_deref()
            && !base.eq_ignore_ascii_case("EUR")
        {
            return Err(format!("unexpected fx base currency: {base}"));
        }
        let rates = sanitize_rates(parsed.rates);
        if rates.is_empty() {
            return Err("no valid exchange rates in response".to_owned());
        }
        Ok(Self {
            rates,
            updated_unix: now_unix,
        })
    }

    /// Loads cached rates from `path`, falling back to empty rates on missing or corrupt data.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let Ok(mut loaded) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        loaded.rates = sanitize_rates(loaded.rates);
        loaded
    }

    /// Atomically persists the cached rates to `path`, creating parent directories as needed.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_json_atomic(path, self, "fx-rates.json")
    }

    /// Returns `true` when rates are empty or older than 12 hours (`43_200` seconds).
    #[must_use]
    pub fn is_stale(&self, now_unix: u64) -> bool {
        self.rates.is_empty() || now_unix.saturating_sub(self.updated_unix) > FX_STALE_SECS
    }
}

struct InFlightGuard(Arc<AtomicBool>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Non-blocking background fetcher for ECB exchange rates that detaches on drop.
#[derive(Debug, Default)]
pub struct FxBridge {
    in_flight: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FxBridge {
    /// Checks cached rates at `path` and spawns a detached background `curl` refresh if stale
    /// and no refresh is already in flight.
    pub fn refresh_if_stale(
        &mut self,
        path: PathBuf,
        now_unix: u64,
        on_update: impl FnOnce(FxRates) + Send + 'static,
    ) {
        let cached = FxRates::load(&path);
        self.refresh_if_needed(path, cached.is_stale(now_unix), now_unix, on_update);
    }

    /// Spawns a detached background `curl` refresh when `is_stale` is true (zero disk I/O on the
    /// caller thread) and no refresh is already in flight.
    pub fn refresh_if_needed(
        &mut self,
        path: PathBuf,
        is_stale: bool,
        now_unix: u64,
        on_update: impl FnOnce(FxRates) + Send + 'static,
    ) {
        if !is_stale {
            return;
        }
        if self
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let guard = InFlightGuard(Arc::clone(&self.in_flight));
        let handle = thread::Builder::new()
            .name("gary-fx-fetch".to_owned())
            .spawn(move || {
                let _guard = guard;
                let Ok(output) = Command::new(CURL_BIN)
                    .stdin(Stdio::null())
                    .args(["-fsS", "--max-time", "8", FRANKFURTER_URL])
                    .output()
                else {
                    return;
                };
                if !output.status.success() {
                    return;
                }
                let Ok(body) = String::from_utf8(output.stdout) else {
                    return;
                };
                let Ok(rates) = FxRates::parse_frankfurter_json(&body, now_unix) else {
                    return;
                };
                drop(rates.save(&path));
                on_update(rates);
            })
            .ok();
        self.handle = handle;
    }
}

impl Drop for FxBridge {
    fn drop(&mut self) {
        // Detach rather than join so shutdown never blocks on curl's timeout.
        drop(self.handle.take());
    }
}

pub(crate) fn normalize_code_bytes(code: &str) -> Option<[u8; 3]> {
    let bytes = code.as_bytes();
    if bytes.len() != 3 {
        return None;
    }
    let b0 = bytes.first()?.to_ascii_uppercase();
    let b1 = bytes.get(1)?.to_ascii_uppercase();
    let b2 = bytes.get(2)?.to_ascii_uppercase();
    if !b0.is_ascii_alphabetic() || !b1.is_ascii_alphabetic() || !b2.is_ascii_alphabetic() {
        return None;
    }
    Some([b0, b1, b2])
}

fn sanitize_rates(raw: BTreeMap<String, f64>) -> BTreeMap<String, f64> {
    let mut clean = BTreeMap::new();
    for (code, rate) in raw {
        if !rate.is_finite() || rate <= 0.0 {
            continue;
        }
        let Some(upper) = normalize_code_bytes(&code) else {
            continue;
        };
        let Ok(key) = std::str::from_utf8(&upper) else {
            continue;
        };
        if key == "EUR" {
            continue;
        }
        clean.insert(key.to_owned(), rate);
    }
    clean
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use tear_pbt::prelude::*;

    use super::{FX_STALE_SECS, FxBridge, FxRates, InFlightGuard};

    static NEXT_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let seq = NEXT_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("gary-launcher-fx-{}-{seq}", std::process::id()));
            drop(fs::remove_dir_all(&dir));
            fs::create_dir_all(&dir).expect("create tempdir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    #[tear_pbt::test]
    fn parse_frankfurter_and_convert_round_trip() {
        let json = r#"{"amount":1.0,"base":"EUR","date":"2026-12-18","rates":{"usd":1.1,"GBP":0.85,"JPY":165.0,"BAD":0.0,"NEG":-2.0,"TOOLONG":1.5,"EUR":9.0}}"#;
        property(
            gens::i64_range(1..=1_000_000).map(|n| n as f64 / 100.0),
            |_cx, amount| {
                let fx = FxRates::parse_frankfurter_json(json, 1_000).expect("parse fx json");
                prop_assert_eq!(fx.updated_unix, 1_000);
                prop_assert_eq!(fx.rates.len(), 3);
                prop_assert_eq!(fx.rate_for("EUR"), Some(1.0));
                prop_assert_eq!(fx.rate_for("eur"), Some(1.0));
                prop_assert_eq!(fx.rate_for("USD"), Some(1.1));
                prop_assert_eq!(fx.rate_for("BAD"), None);
                prop_assert_eq!(fx.rate_for("NEG"), None);
                prop_assert_eq!(fx.rate_for("ZZZ"), None);

                let usd = fx.convert(amount, "EUR", "USD").expect("eur to usd");
                let back = fx.convert(usd, "usd", "eur").expect("usd to eur");
                prop_assert!((back - amount).abs() < 1e-9);

                let gbp = fx.convert(amount, "USD", "GBP").expect("usd to gbp");
                let back_usd = fx.convert(gbp, "gbp", "usd").expect("gbp to usd");
                prop_assert!((back_usd - amount).abs() < 1e-9);

                prop_assert_eq!(fx.convert(amount, "USD", "usd"), Some(amount));
                prop_assert_eq!(fx.convert(f64::NAN, "EUR", "USD"), None);
                prop_assert_eq!(fx.convert(f64::INFINITY, "EUR", "USD"), None);
                prop_assert_eq!(fx.convert(amount, "XXX", "USD"), None);

                prop_assert!(
                    FxRates::parse_frankfurter_json(r#"{"base":"USD","rates":{"EUR":0.9}}"#, 1)
                        .is_err()
                );
                prop_assert!(
                    FxRates::parse_frankfurter_json(r#"{"base":"EUR","rates":{}}"#, 1).is_err()
                );
                prop_assert!(FxRates::parse_frankfurter_json("{broken", 1).is_err());
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn stale_check_and_atomic_save_load_work() {
        property(gens::u64_range(100..=1_000_000), |_cx, now| {
            let empty = FxRates::default();
            prop_assert!(empty.is_stale(now));

            let json = r#"{"base":"EUR","rates":{"USD":1.08,"JPY":162.5}}"#;
            let fx = FxRates::parse_frankfurter_json(json, now).expect("parse");
            prop_assert!(!fx.is_stale(now));
            prop_assert!(!fx.is_stale(now + FX_STALE_SECS));
            prop_assert!(fx.is_stale(now + FX_STALE_SECS + 1));

            let dir = TempDir::new();
            let path = dir.0.join("nested").join("fx.json");
            prop_assert_eq!(FxRates::load(&path), FxRates::default());
            fx.save(&path).expect("save fx");
            prop_assert_eq!(FxRates::load(&path), fx);

            fs::write(&path, b"not json").expect("corrupt fx");
            prop_assert_eq!(FxRates::load(&path), FxRates::default());
        })
        .check();
    }

    #[tear_pbt::test]
    fn fx_bridge_in_flight_guard_skips_reentrant_refresh_and_resets_on_drop() {
        property(gens::u64_range(100..=10_000), |_cx, now| {
            let dir = TempDir::new();
            let path = dir.0.join("fx.json");
            let flag = Arc::new(AtomicBool::new(false));
            let mut bridge = FxBridge {
                in_flight: Arc::clone(&flag),
                handle: None,
            };

            let guard = InFlightGuard(Arc::clone(&flag));
            flag.store(true, Ordering::Release);
            bridge.refresh_if_stale(path.clone(), now, |_| {});
            prop_assert!(bridge.handle.is_none());
            prop_assert!(flag.load(Ordering::Acquire));

            drop(guard);
            prop_assert!(!flag.load(Ordering::Acquire));

            let fx = FxRates::parse_frankfurter_json(r#"{"base":"EUR","rates":{"USD":1.1}}"#, now)
                .expect("parse");
            fx.save(&path).expect("save");
            bridge.refresh_if_stale(path, now, |_| {});
            prop_assert!(bridge.handle.is_none());
            prop_assert!(!flag.load(Ordering::Acquire));
        })
        .check();
    }
}
