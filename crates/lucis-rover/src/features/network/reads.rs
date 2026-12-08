use super::state::{NetworkState, ServerState};
use crate::{
    network::{self, Computer, NetError, ReadReport, Share},
    services::tasks::{CancelToken, LatestQuery, TaskOutcome, Wake},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
};

const SHARE_READS: usize = 2;
const STREAM_CAPACITY: usize = 64;

type ShareWork = Box<dyn FnOnce(&CancelToken) -> ReadReport<Share> + Send>;

struct ShareJob {
    key: String,
    wake: Wake,
    work: ShareWork,
}

#[derive(Default)]
pub(super) struct Reads {
    discovery: LatestQuery<ReadReport<Computer>>,
    stream: Option<Receiver<Computer>>,
    shares: HashMap<String, LatestQuery<ReadReport<Share>>>,
    queued: VecDeque<ShareJob>,
    stale: HashSet<String>,
    closing: bool,
    resume_discovery: bool,
    resume_shares: HashSet<String>,
}

impl NetworkState {
    pub(crate) fn reads_running(&self) -> bool {
        self.reads.discovery.is_busy()
            || !self.reads.shares.is_empty()
            || !self.reads.queued.is_empty()
    }

    pub(super) fn reads_closing(&self) -> bool {
        self.reads.closing
    }

    pub(super) fn scan(&mut self, wake: &Wake) -> Result<(), String> {
        self.scan_using(wake, |cancel, tx, wake| {
            network::discover(cancel.flag(), |computer| {
                match tx.try_send(computer.clone()) {
                    Ok(()) => wake.request(),
                    // The terminal report retains every result, even if a preview is skipped.
                    Err(TrySendError::Full(_)) => {}
                    Err(TrySendError::Disconnected(_)) => cancel.cancel(),
                }
            })
        })
    }

    fn scan_using(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(&CancelToken, SyncSender<Computer>, Wake) -> ReadReport<Computer>
        + Send
        + 'static,
    ) -> Result<(), String> {
        if self.reads.closing {
            return Err("Choose Keep running before refreshing network discovery.".into());
        }
        let (tx, rx) = mpsc::sync_channel(STREAM_CAPACITY);
        let worker_wake = wake.clone();
        let result = self
            .reads
            .discovery
            .request("network-discovery", wake, move |cancel| {
                work(cancel, tx, worker_wake)
            });
        self.reads.stream = result.as_ref().ok().map(|_| rx);
        self.scanning = result.is_ok();
        self.discovery_error = result.as_ref().err().map(ToString::to_string);
        if let Err(error) = result {
            self.discovery_failed(error.to_string());
            return Err(error.to_string());
        }
        Ok(())
    }

    pub(super) fn load_shares(&mut self, server: String, wake: &Wake) -> Result<(), String> {
        let target = server.clone();
        self.shares_using(server, wake, move |cancel| {
            network::shares(&target, cancel.flag())
        })
    }

    fn shares_using(
        &mut self,
        server: String,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> ReadReport<Share> + Send + 'static,
    ) -> Result<(), String> {
        if self.reads.closing {
            return Err("Choose Keep running before refreshing shared folders.".into());
        }
        let key = server.to_lowercase();
        let job = ShareJob {
            key: key.clone(),
            wake: wake.clone(),
            work: Box::new(work),
        };
        let result = if let Some(query) = self.reads.shares.get_mut(&key) {
            query
                .request("network-shares", &job.wake, job.work)
                .map_err(|error| error.to_string())
        } else if self.reads.shares.len() < SHARE_READS {
            self.start_share(job)
        } else {
            self.reads.queued.retain(|job| job.key != key);
            if self.reads.queued.len() == SHARE_READS {
                Err("Network share reads are busy. Retry when an earlier read returns.".into())
            } else {
                self.reads.queued.push_back(job);
                Ok(())
            }
        };
        self.reads.stale.remove(&key);
        if let Err(error) = &result {
            self.shares_failed(key, error.clone());
        } else if !matches!(self.servers.get(&key), Some(ServerState::Ready(..))) {
            self.servers.insert(key, ServerState::Loading);
        }
        result
    }

    fn start_share(&mut self, job: ShareJob) -> Result<(), String> {
        let mut query = LatestQuery::default();
        query
            .request("network-shares", &job.wake, job.work)
            .map_err(|error| error.to_string())?;
        self.reads.shares.insert(job.key, query);
        Ok(())
    }

    pub(super) fn shares_loading(&self, server: &str) -> bool {
        let key = server.to_lowercase();
        self.reads.shares.contains_key(&key) || self.reads.queued.iter().any(|job| job.key == key)
    }

    pub(super) fn needs_shares(&self, server: &str) -> bool {
        let key = server.to_lowercase();
        !self.servers.contains_key(&key) || self.reads.stale.contains(&key)
    }

    pub(super) fn keep_share_targets(&mut self, targets: &HashSet<String>) {
        for (key, query) in &mut self.reads.shares {
            if !targets.contains(key) {
                query.cancel();
                self.reads.stale.insert(key.clone());
            }
        }
        self.reads.stale.extend(
            self.reads
                .queued
                .iter()
                .filter(|job| !targets.contains(&job.key))
                .map(|job| job.key.clone()),
        );
        self.reads.queued.retain(|job| targets.contains(&job.key));
        self.servers
            .retain(|key, state| targets.contains(key) || !matches!(state, ServerState::Loading));
    }

    pub(super) fn invalidate_server(&mut self, server: &str) {
        let key = server.to_lowercase();
        if let Some(query) = self.reads.shares.get_mut(&key) {
            query.cancel();
        }
        self.reads.queued.retain(|job| job.key != key);
        self.reads.stale.remove(&key);
        self.servers.remove(&key);
    }

    pub(crate) fn poll_reads(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        let update = self.reads.discovery.poll_outcomes();
        if let Some(rx) = &self.reads.stream {
            let found: Vec<_> = rx.try_iter().collect();
            for computer in found {
                self.found_computer(computer);
            }
        }
        if let Some(outcome) = update.retired {
            retired("network discovery", outcome, &mut notices);
        }
        if let Some(outcome) = update.current {
            let report = current(outcome);
            if let Some(error) = &report.error {
                notices.push(format!("Network discovery: {}", error.message));
            }
            self.computers_loaded(report);
            self.reads.stream = None;
        }

        let mut completed = Vec::new();
        for (key, query) in &mut self.reads.shares {
            let update = query.poll_outcomes();
            if let Some(outcome) = update.retired {
                retired(&format!("share read for {key}"), outcome, &mut notices);
            }
            if let Some(outcome) = update.current {
                completed.push((key.clone(), current(outcome)));
            }
        }
        for (key, report) in completed {
            if let Some(error) = &report.error {
                notices.push(format!("Shared folders on {key}: {}", error.message));
            }
            self.shares_loaded(key, report);
        }
        self.reads.shares.retain(|_, query| query.is_busy());
        while !self.reads.closing && self.reads.shares.len() < SHARE_READS {
            let Some(job) = self.reads.queued.pop_front() else {
                break;
            };
            let key = job.key.clone();
            if let Err(error) = self.start_share(job) {
                notices.push(format!("Shared folders on {key}: {error}"));
                self.shares_failed(key, error);
            }
        }
        notices
    }

    pub(crate) fn close_reads(&mut self) {
        self.reads.closing = true;
        self.reads.resume_discovery |= self.reads.discovery.is_busy();
        self.reads
            .resume_shares
            .extend(self.reads.shares.keys().cloned());
        self.reads
            .resume_shares
            .extend(self.reads.queued.iter().map(|job| job.key.clone()));
        self.reads
            .stale
            .extend(self.reads.resume_shares.iter().cloned());
        self.reads.discovery.cancel();
        self.reads.stream = None;
        self.scanning = false;
        for query in self.reads.shares.values_mut() {
            query.cancel();
        }
        self.reads.queued.clear();
        self.servers
            .retain(|_, state| !matches!(state, ServerState::Loading));
    }

    pub(crate) fn resume_reads(&mut self) -> (bool, HashSet<String>) {
        self.reads.closing = false;
        (
            std::mem::take(&mut self.reads.resume_discovery),
            std::mem::take(&mut self.reads.resume_shares),
        )
    }

    fn discovery_failed(&mut self, message: String) {
        self.computers_loaded(ReadReport {
            error: Some(NetError { code: 0, message }),
            ..Default::default()
        });
    }

    fn shares_failed(&mut self, key: String, message: String) {
        self.shares_loaded(
            key,
            ReadReport {
                error: Some(NetError { code: 0, message }),
                ..Default::default()
            },
        );
    }
}

fn current<T>(outcome: TaskOutcome<ReadReport<T>>) -> ReadReport<T> {
    let mut report = match outcome.result {
        Ok(report) => report,
        Err(error) => ReadReport {
            error: Some(NetError {
                code: 0,
                message: error.to_string(),
            }),
            ..Default::default()
        },
    };
    if let Some(error) = outcome.exit_error {
        match &mut report.error {
            Some(existing) => {
                existing.message.push('\n');
                existing.message.push_str(&error.to_string());
            }
            None => {
                report.error = Some(NetError {
                    code: 0,
                    message: error.to_string(),
                })
            }
        }
    }
    report
}

fn retired<T>(label: &str, outcome: TaskOutcome<ReadReport<T>>, notices: &mut Vec<String>) {
    let error = match outcome.result {
        Ok(report) => report.error.map(|error| error.message),
        Err(error) => Some(error.to_string()),
    };
    for error in error
        .into_iter()
        .chain(outcome.exit_error.map(|error| error.to_string()))
    {
        notices.push(format!("A retired {label} failed: {error}"));
    }
}

#[cfg(test)]
mod tests;
