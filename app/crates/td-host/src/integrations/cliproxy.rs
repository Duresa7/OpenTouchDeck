use super::*;
use crate::sources::{CliProxy, Config, Info, KeyStore, Source};
use secrets::BoundKeys;
use serde_json::json;
use std::time::Instant;
use td_core::{
    layout::{StreamType, TileRender},
    live::LiveValue,
};

/// How long a reading stays valid: two poll intervals and a margin, so the next poll (which
/// starts `interval_s` after the last one finished) lands before it runs out.
fn live_ttl_ms(interval_s: u64) -> u64 {
    interval_s.saturating_mul(2_000).saturating_add(30_000)
}

/// The reset stream paired with a CLIProxyAPI limit percentage.
pub fn limit_reset_stream(field: &str) -> Option<&'static str> {
    match field {
        "five_hour_pct" => Some("five_hour_reset"),
        "seven_day_pct" => Some("seven_day_reset"),
        _ => None,
    }
}

/// A Device keeps a live value for at most a minute (`live::TTL_MAX_MS`), and the router sends
/// a sample again only when its id changes. While a reading stays valid its sample id moves on
/// this often, so the router refreshes it before the Device lets it go stale.
const KEEPALIVE_MS: u64 = 30_000;
/// `td_link::live::TTL_MAX_MS`: the longest a Device keeps one live value.
const WIRE_TTL_MAX_MS: u64 = 60_000;

fn numeric_sample(
    reading: &crate::sources::Reading,
    now_ms: u64,
    interval_s: u64,
) -> Option<LiveSample> {
    let age = now_ms.saturating_sub(reading.updated);
    let remaining = live_ttl_ms(interval_s).saturating_sub(age);
    if reading.stale || remaining == 0 {
        return None;
    }
    let value = match reading.field.as_str() {
        "five_hour_pct" | "seven_day_pct" => reading.bar * 100.0,
        "success" | "failed" | "recent_10m" => reading.value.parse().ok()?,
        _ => return None,
    };
    Some(LiveSample {
        account: reading.account.clone(),
        stream: reading.field.clone(),
        sample: reading.updated + age / KEEPALIVE_MS * KEEPALIVE_MS,
        ttl_ms: remaining.clamp(1_000, WIRE_TTL_MAX_MS) as u32,
        value: LiveValue::Number(value),
    })
}

pub(super) const ID: &str = "cliproxyapi";
pub(super) const MANAGEMENT_KEY: &str = "management_key";

// An all-accounts meter shows the highest use, so its caption uses that window's reset.
fn reset_sample(
    percent: &LiveSample,
    accounts: &[crate::sources::cliproxy::Account],
    now_ms: u64,
) -> Option<LiveSample> {
    let stream = limit_reset_stream(&percent.stream)?;
    let window = accounts
        .iter()
        .filter(|account| percent.account.is_empty() || percent.account == account.key)
        .filter_map(|account| match stream {
            "five_hour_reset" => account.five_hour.as_ref(),
            _ => account.seven_day.as_ref(),
        })
        .max_by(|a, b| a.pct.total_cmp(&b.pct))?;
    let seconds = window
        .resets_at?
        .saturating_sub((now_ms / 1000) as i64)
        .max(0);
    Some(LiveSample {
        stream: stream.into(),
        value: LiveValue::Number(seconds as f64),
        ..percent.clone()
    })
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    enabled: bool,
    url: String,
    interval_s: u64,
}
#[derive(Clone)]
struct CliProxyIntegration {
    generation: u64,
    refreshes: u64,
    revision: u64,
    detail: Option<CliProxyDetail>,
    settings: Settings,
    legacy: Config,
    file: Option<PathBuf>,
    keys: Arc<BoundKeys>,
    source: CliProxy,
    fetch: Arc<dyn Fn() -> Box<dyn crate::sources::Fetch> + Send + Sync>,
    next: Option<Instant>,
    last_request: Option<Instant>,
    readings: Vec<crate::sources::Reading>,
    delivery: BTreeMap<String, Delivery>,
}
fn create(env: &Environment) -> Result<Box<dyn Integration>, Error> {
    let legacy = env
        .config_file
        .as_ref()
        .map(|p| Config::load(p))
        .unwrap_or_default();
    let keys = Arc::new(BoundKeys::from_config(
        env.secrets.clone(),
        &legacy.cliproxy_url,
    ));
    Ok(Box::new(CliProxyIntegration {
        generation: 0,
        refreshes: 0,
        revision: 0,
        detail: None,
        settings: Settings {
            enabled: legacy.cliproxy,
            url: legacy.cliproxy_url.clone(),
            interval_s: legacy.cliproxy_interval_s.max(60),
        },
        source: CliProxy::new(&legacy.cliproxy_url, keys.clone(), (env.fetch)()),
        legacy,
        file: env.config_file.clone(),
        keys,
        fetch: env.fetch.clone(),
        next: Some(Instant::now()),
        last_request: None,
        readings: Vec::new(),
        delivery: BTreeMap::new(),
    }))
}
inventory::submit! { Registration(create) }
impl CliProxyIntegration {
    fn reset(&mut self) {
        self.generation += 1;
        self.source = CliProxy::new(&self.settings.url, self.keys.clone(), (self.fetch)());
        self.next = Some(Instant::now());
        self.readings.clear();
        self.update_detail();
    }
    fn update_detail(&mut self) {
        let Info::Proxy(info) = self.source.info();
        let window = |w: crate::sources::cliproxy::Window| UsageWindow {
            pct: w.pct,
            resets_at_ms: w.resets_at.and_then(|at| at.checked_mul(1000)),
        };
        let detail = info.polled.map(|polled_ms| CliProxyDetail {
            polled_ms,
            accounts: info
                .accounts
                .into_iter()
                .map(|a| AccountUsage {
                    provider: a.provider,
                    account: a.email,
                    status: a.status,
                    success: a.success,
                    failed: a.failed,
                    recent_10m: a.recent_10m,
                    plan: a.plan,
                    five_hour: a.five_hour.map(window),
                    seven_day: a.seven_day.map(window),
                    error: a.usage_error,
                })
                .collect(),
        });
        if self.detail != detail {
            self.detail = detail;
            self.revision = self.revision.saturating_add(1);
        }
    }
    fn field(field: &str) -> Result<(), Error> {
        if field == MANAGEMENT_KEY {
            Ok(())
        } else {
            Err(Error::ConfigInvalid)
        }
    }
}
impl Integration for CliProxyIntegration {
    fn prepare_poll(&mut self) -> Option<Poll> {
        let now = Instant::now();
        if !self.settings.enabled
            || self.next.is_none_or(|next| now < next)
            || self
                .last_request
                .is_some_and(|last| now.duration_since(last) < crate::sources::PROXY_REFRESH_FLOOR)
        {
            return None;
        }
        let mut snapshot = self.clone();
        self.last_request = Some(now);
        Some(Box::new(move || {
            snapshot.tick();
            Box::new(snapshot)
        }))
    }
    fn apply_poll(&mut self, state: PollState) {
        let Ok(state) = state.downcast::<Self>() else {
            return;
        };
        if self.generation == state.generation {
            self.source = state.source;
            self.readings = state.readings;
            self.detail = state.detail;
            self.revision = state.revision;
            self.next = if self.refreshes == state.refreshes {
                state.next
            } else {
                Some(Instant::now())
            };
        }
    }
    fn request_refresh(&mut self) {
        self.refreshes += 1;
        self.next = Some(Instant::now());
    }

    fn summary(&self) -> IntegrationSummary {
        let Info::Proxy(info) = self.source.info();
        let (state, message) = match self.keys.get() {
            Err(_) => ("error", Some("Credential store unavailable".into())),
            Ok(None) => ("not_configured", None),
            Ok(Some(_)) => {
                if info.ok == Some(false) {
                    ("error", info.error)
                } else {
                    ("ok", None)
                }
            }
        };
        let streams = [
            ("status", "text", None),
            ("success", "numeric", Some("requests")),
            ("failed", "numeric", Some("requests")),
            ("recent_10m", "numeric", Some("requests")),
            ("five_hour_pct", "numeric", Some("%")),
            ("seven_day_pct", "numeric", Some("%")),
            ("five_hour_reset", "numeric", Some("s")),
            ("seven_day_reset", "numeric", Some("s")),
            ("plan", "text", None),
        ]
        .into_iter()
        .map(|(id, kind, unit)| DataStream {
            id: id.into(),
            kind: kind.into(),
            unit: unit.map(str::to_owned),
            settable: false,
        })
        .collect::<Vec<_>>();
        let presets = [
            ("status", "Account status"),
            ("success", "Requests OK"),
            ("failed", "Requests failed"),
            ("recent_10m", "Requests 10 min"),
            ("five_hour_pct", "5-hour used"),
            ("seven_day_pct", "7-day used"),
            ("five_hour_reset", "5-hour reset in"),
            ("seven_day_reset", "7-day reset in"),
            ("plan", "Plan"),
        ]
        .into_iter()
        .map(|(id, name)| {
            let meter = limit_reset_stream(id).is_some();
            PresetTile {
                id: id.into(),
                name: name.into(),
                action: json!({"type":"widget","source":"cliproxyapi","field":id,"account":""}),
                render: meter.then_some(TileRender::Meter),
                streams: meter.then(|| {
                    BTreeMap::from([
                        ("value".into(), StreamType::Number),
                        ("caption".into(), StreamType::Number),
                    ])
                }),
                warn: None,
                style: meter.then(|| "bar".into()),
                input: false,
            }
        })
        .collect();
        IntegrationSummary {
            revision: self.revision,
            id: ID.into(),
            name: "CLIProxyAPI".into(),
            icon: "activity".into(),
            enabled: self.settings.enabled,
            status: IntegrationStatus {
                state: state.into(),
                message,
                delivery: self.delivery.values().cloned().collect(),
            },
            config_schema: [
                ("enabled", "boolean", false),
                ("url", "string", false),
                ("interval_s", "integer", false),
                (MANAGEMENT_KEY, "string", true),
            ]
            .into_iter()
            .map(|(name, kind, secret)| ConfigField {
                name: name.into(),
                kind: kind.into(),
                secret,
            })
            .collect(),
            streams,
            actions: vec!["refresh".into()],
            presets,
        }
    }
    fn view(&self) -> Result<IntegrationView, Error> {
        Ok(IntegrationView {
            detail: self.detail.clone(),
            summary: self.summary(),
            config: serde_json::to_value(&self.settings).unwrap(),
            secrets: BTreeMap::from([(
                MANAGEMENT_KEY.into(),
                SecretState {
                    set: self.keys.get().map_err(|_| Error::Credentials)?.is_some(),
                },
            )]),
        })
    }
    fn configure(&mut self, config: Value) -> Result<IntegrationView, Error> {
        let mut settings: Settings =
            serde_json::from_value(config).map_err(|_| Error::ConfigInvalid)?;
        settings.url = settings.url.trim().trim_end_matches('/').into();
        secrets::origin(&settings.url).map_err(|_| Error::ConfigInvalid)?;
        settings.interval_s = settings.interval_s.max(60);
        if settings == self.settings {
            return self.view();
        }
        self.generation += 1;
        self.keys
            .rebind(&settings.url)
            .map_err(|_| Error::Credentials)?;
        let mut config = self.legacy.clone();
        config.cliproxy = settings.enabled;
        config.cliproxy_url = settings.url.clone();
        config.cliproxy_interval_s = settings.interval_s;
        if let Some(file) = &self.file
            && config.save(file).is_err()
        {
            self.keys
                .rebind(&self.settings.url)
                .map_err(|_| Error::Credentials)?;
            return Err(Error::Storage);
        }
        self.settings = settings;
        self.legacy = config;
        self.reset();
        self.view()
    }
    /// Saves only `enabled`. `configure` would normalize the stored URL and rebind the management key,
    /// which a switch must not touch.
    fn set_enabled(&mut self, enabled: bool) -> Result<IntegrationView, Error> {
        if enabled != self.settings.enabled {
            let mut config = self.legacy.clone();
            config.cliproxy = enabled;
            if let Some(file) = &self.file {
                config.save(file).map_err(|_| Error::Storage)?;
            }
            self.settings.enabled = enabled;
            self.legacy = config;
            self.reset();
        }
        self.view()
    }
    fn secret_put(&mut self, field: &str, value: &str) -> Result<(), Error> {
        Self::field(field)?;
        if value.trim().is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err(Error::ConfigInvalid);
        }
        self.keys
            .set(value.trim())
            .map_err(|_| Error::Credentials)?;
        self.reset();
        Ok(())
    }
    fn secret_delete(&mut self, field: &str) -> Result<(), Error> {
        Self::field(field)?;
        self.keys.clear().map_err(|_| Error::Credentials)?;
        self.reset();
        Ok(())
    }
    fn refresh(&mut self) {
        let now = Instant::now();
        if self.settings.enabled
            && self
                .last_request
                .is_none_or(|last| now.duration_since(last) >= crate::sources::PROXY_REFRESH_FLOOR)
        {
            self.last_request = Some(now);
            self.readings = self.source.refresh();
            self.update_detail();
            self.next = Instant::now()
                .checked_add(std::time::Duration::from_secs(self.settings.interval_s));
        }
    }
    fn tick(&mut self) {
        let now = Instant::now();
        if self.settings.enabled
            && self.next.is_some_and(|next| now >= next)
            && self
                .last_request
                .is_none_or(|last| now.duration_since(last) >= crate::sources::PROXY_REFRESH_FLOOR)
        {
            self.last_request = Some(now);
            self.readings = self.source.poll();
            self.update_detail();
            self.next = Instant::now()
                .checked_add(std::time::Duration::from_secs(self.settings.interval_s));
        }
    }
    fn readings(&self) -> Vec<crate::sources::Reading> {
        self.readings.clone()
    }
    fn live(&self) -> Vec<LiveSample> {
        if !self.settings.enabled {
            return Vec::new();
        }
        let now_ms = crate::sources::unix_ms(std::time::SystemTime::now());
        self.readings
            .iter()
            .filter_map(|reading| numeric_sample(reading, now_ms, self.settings.interval_s))
            .flat_map(|sample| {
                let reset = reset_sample(&sample, self.source.accounts(), now_ms);
                std::iter::once(sample).chain(reset)
            })
            .collect()
    }
    fn delivered(&mut self, delivery: Delivery) {
        self.delivery.insert(delivery.device.clone(), delivery);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::Reading;

    #[test]
    fn limit_captions_use_the_selected_or_highest_usage_accounts_reset() {
        use crate::sources::cliproxy::{Account, Window};
        let account = |key: &str, pct, resets_at| Account {
            key: key.into(),
            provider: String::new(),
            email: String::new(),
            status: String::new(),
            success: 0,
            failed: 0,
            recent_10m: 0,
            plan: None,
            five_hour: Some(Window {
                pct,
                resets_at: Some(resets_at),
                reset_in: None,
            }),
            seven_day: None,
            usage_error: None,
            insecure_http: false,
        };
        let accounts = [account("first", 40.0, 1200), account("second", 80.0, 3600)];
        let mut percent = LiveSample {
            account: String::new(),
            stream: "five_hour_pct".into(),
            sample: 1000,
            ttl_ms: 59_000,
            value: LiveValue::Number(80.0),
        };

        let all_accounts = reset_sample(&percent, &accounts, 1000).unwrap();
        assert_eq!(all_accounts.stream, "five_hour_reset");
        assert_eq!(all_accounts.value, LiveValue::Number(3599.0));
        assert_eq!(all_accounts.ttl_ms, percent.ttl_ms);
        assert_eq!(all_accounts.sample, percent.sample);

        percent.account = "first".into();
        let selected = reset_sample(&percent, &accounts, 1000).unwrap();
        assert_eq!(selected.account, "first");
        assert_eq!(selected.value, LiveValue::Number(1199.0));
    }

    #[test]
    fn limits_get_percent_samples_that_expire_with_the_reading() {
        let mut reading = Reading::new(
            "cliproxyapi",
            "",
            "five_hour_pct",
            "42%",
            0.42,
            1_000,
            false,
        );
        let sample = numeric_sample(&reading, 2_000, 60).unwrap();
        assert_eq!(sample.value, LiveValue::Number(42.0));
        // The wire caps a live value at a minute; the sample id moves on every 30 s so the
        // router sends it again before that minute runs out.
        assert_eq!(sample.ttl_ms, 60_000);
        assert_eq!(sample.sample, 1_000);
        let later = numeric_sample(&reading, 1_000 + 45_000, 60).unwrap();
        assert_eq!(later.sample, 31_000);
        assert_eq!(later.value, sample.value);
        // The next poll starts an interval after the last one finished, so a reading must
        // outlive one interval plus the poll's own time, at any interval.
        for interval_s in [60, 300] {
            let next_poll = 1_000 + interval_s * 1_000 + 20_000;
            assert!(numeric_sample(&reading, next_poll, interval_s).is_some());
            assert!(
                numeric_sample(&reading, 1_000 + live_ttl_ms(interval_s), interval_s).is_none()
            );
        }
        reading.stale = true;
        assert!(numeric_sample(&reading, 2_000, 60).is_none());
    }
}
