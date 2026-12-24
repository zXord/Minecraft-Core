use super::*;
use crate::net::ProviderStatus;
use std::collections::VecDeque;
use std::time::Instant;

const TTL: Duration = Duration::from_secs(300);
const RETRIES: u32 = 2;

#[derive(Default)]
pub(in crate::desktop) struct Cache(VecDeque<(Filter, Instant, catalog::Page)>);
impl Cache {
    pub(super) fn find(&mut self, key: &Filter, now: Instant) -> Option<catalog::Page> {
        self.0
            .retain(|(_, time, _)| now.saturating_duration_since(*time) < TTL);
        self.0
            .iter()
            .find(|(f, _, _)| f == key)
            .map(|(_, _, page)| page.clone())
    }
    pub(in crate::desktop) fn save(&mut self, key: Filter, now: Instant, data: &catalog::Page) {
        self.0.retain(|(filter, _, _)| filter != &key);
        if self.0.len() >= 16 {
            self.0.pop_front();
        }
        self.0.push_back((key, now, data.clone()));
    }
}

fn retry_in(error: &anyhow::Error, n: u32) -> Option<Duration> {
    let fallback = Duration::from_secs(1 << n);
    if let Some(status) = error.downcast_ref::<ProviderStatus>() {
        if status.code.as_u16() == 429 || status.code.is_server_error() {
            let wait = status.retry_after.unwrap_or_default().max(fallback);
            return (wait <= Duration::from_secs(30)).then_some(wait);
        }
    } else if let Some(cause) = error.downcast_ref::<reqwest::Error>()
        && (cause.is_timeout() || cause.is_connect() || cause.is_body())
    {
        return Some(fallback);
    }
    None
}

fn wait(job: &Job, delay: Duration) -> Result<()> {
    let start = Instant::now();
    while let Some(remaining) = delay.checked_sub(start.elapsed()) {
        job.check()?;
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
    job.check()
}
fn attempt<T>(
    job: &Job,
    mut search: impl FnMut() -> Result<T>,
    mut pause: impl FnMut(Duration) -> Result<()>,
) -> Result<T> {
    for n in 0..=RETRIES {
        job.check()?;
        match search() {
            Ok(page) => {
                job.check()?;
                return Ok(page);
            }
            Err(error) => {
                job.check()?;
                if n < RETRIES
                    && let Some(delay) = retry_in(&error, n)
                {
                    pause(delay)?;
                } else {
                    return Err(error);
                }
            }
        }
    }
    unreachable!()
}

pub(super) fn load(
    web: &crate::net::Web,
    filters: &Filter,
    job: &Job,
    delay: Duration,
) -> Result<catalog::Page> {
    wait(job, delay)?;
    attempt(
        job,
        || catalog::search(web, filters),
        |backoff| wait(job, backoff),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status(code: u16, seconds: u64) -> anyhow::Error {
        anyhow::Error::new(ProviderStatus {
            code: reqwest::StatusCode::from_u16(code).unwrap(),
            retry_after: Some(Duration::from_secs(seconds)),
        })
        .context("catalog lookup")
    }
    #[test]
    fn retry_is_bounded_cancellable_and_respects_provider_delays() -> Result<()> {
        let job = Job::default();
        let mut attempts = 0;
        let mut delays = vec![];
        let page = attempt(
            &job,
            || {
                attempts += 1;
                match attempts {
                    1 => Err(status(503, 0)),
                    2 => Err(status(429, 4)),
                    _ => Ok("page"),
                }
            },
            |d| {
                delays.push(d.as_secs());
                Ok(())
            },
        )?;
        assert_eq!(page, "page");
        assert_eq!(delays, [1, 4]);
        assert_eq!(retry_in(&status(429, 0), 1), Some(Duration::from_secs(2)));
        for (code, delay, max) in [(403, 0, 1), (429, 60, 1), (500, 0, 3)] {
            attempts = 0;
            assert!(
                attempt::<()>(
                    &job,
                    || {
                        attempts += 1;
                        Err(status(code, delay))
                    },
                    |_| Ok(())
                )
                .is_err()
            );
            assert_eq!(attempts, max);
        }
        attempts = 0;
        assert!(
            attempt::<()>(
                &job,
                || {
                    attempts += 1;
                    Err(status(429, 0))
                },
                |_| {
                    job.cancel();
                    Ok(())
                }
            )
            .is_err()
        );
        assert_eq!(attempts, 1);
        assert!(wait(&job, Duration::from_secs(2)).is_err());
        Ok(())
    }
    #[test]
    fn cache_is_scoped_to_the_current_content_filters_and_expires_at_five_minutes() {
        let mut cache = Cache::default();
        let at = Instant::now();
        let filter = Filter {
            search: "sky".into(),
            ..Default::default()
        };
        let data = catalog::Page {
            total_hits: 4,
            ..Default::default()
        };
        cache.save(filter.clone(), at, &data);
        assert_eq!(
            cache
                .find(&filter, at + TTL - Duration::from_millis(1))
                .unwrap()
                .total_hits,
            4
        );
        for other in [
            Filter {
                page: 2,
                ..filter.clone()
            },
            Filter {
                kind: "shader".into(),
                ..filter.clone()
            },
            Filter {
                side: "server".into(),
                ..filter.clone()
            },
            Filter {
                loader: "fabric".into(),
                ..filter.clone()
            },
        ] {
            assert!(cache.find(&other, at).is_none());
        }
        assert!(cache.find(&filter, at + TTL).is_none());
    }
}
