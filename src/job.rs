//! Background copy job: runs the copy engine on a worker thread and talks to
//! the UI through channels.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::copy::{self, Policy, Progress, Report};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub enum JobEvent {
    /// Scanning is done. If `conflicts` is not empty the worker waits for a
    /// `Decision` before copying anything.
    Scanned {
        conflicts: Vec<PathBuf>,
    },
    Progress(Progress),
    Done(Report),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
}

impl JobKind {
    pub fn verb(self) -> &'static str {
        match self {
            JobKind::Copy => "Copy",
            JobKind::Move => "Move",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Overwrite,
    Skip,
    Cancel,
}

#[derive(Debug)]
pub struct CopyJob {
    pub kind: JobKind,
    events: Receiver<JobEvent>,
    decisions: Sender<Decision>,
    cancel: Arc<AtomicBool>,
    /// Latest progress update, if copying has started.
    pub progress: Option<Progress>,
    /// True while the worker waits for a conflict decision.
    pub awaiting_decision: bool,
    pub target: PathBuf,
    /// For a copy of one entry under a new name (`:cp NEWNAME`): that name,
    /// in `target`.
    pub new_name: Option<OsString>,
    /// Directory the sources were copied from (to clear marks when done).
    pub source_dir: PathBuf,
}

impl CopyJob {
    pub fn start(
        kind: JobKind,
        sources: Vec<PathBuf>,
        source_dir: PathBuf,
        target: PathBuf,
        new_name: Option<OsString>,
    ) -> Self {
        let (event_tx, events) = mpsc::channel();
        let (decisions, decision_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker_target = target.clone();
        let worker_name = new_name.clone();
        thread::spawn(move || {
            let report = run(
                kind,
                &sources,
                &worker_target,
                worker_name.as_deref(),
                &worker_cancel,
                &event_tx,
                &decision_rx,
            );
            // The UI may be gone (app quit); nothing to do then.
            let _ = event_tx.send(JobEvent::Done(report));
        });
        Self {
            kind,
            events,
            decisions,
            cancel,
            progress: None,
            awaiting_decision: false,
            target,
            new_name,
            source_dir,
        }
    }

    /// Where the copy goes: the target directory, or the new name in it.
    pub fn destination(&self) -> PathBuf {
        match &self.new_name {
            Some(name) => self.target.join(name),
            None => self.target.clone(),
        }
    }

    /// Collect pending events. Progress events only update `self.progress`.
    pub fn poll(&mut self) -> Vec<JobEvent> {
        let mut out = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(JobEvent::Progress(p)) => self.progress = Some(p),
                Ok(event) => {
                    if let JobEvent::Scanned { conflicts } = &event {
                        self.awaiting_decision = !conflicts.is_empty();
                    }
                    out.push(event);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The worker died without reporting (it panicked).
                    out.push(JobEvent::Done(Report {
                        errors: vec!["copy worker stopped unexpectedly".into()],
                        ..Report::default()
                    }));
                    break;
                }
            }
        }
        out
    }

    pub fn decide(&mut self, decision: Decision) {
        self.awaiting_decision = false;
        let _ = self.decisions.send(decision);
    }

    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if self.awaiting_decision {
            self.decide(Decision::Cancel);
        }
    }
}

fn run(
    kind: JobKind,
    sources: &[PathBuf],
    target: &Path,
    new_name: Option<&std::ffi::OsStr>,
    cancel: &AtomicBool,
    events: &Sender<JobEvent>,
    decisions: &Receiver<Decision>,
) -> Report {
    let plan = match (new_name, sources) {
        (Some(name), [src]) => copy::scan_to(src, &target.join(name)),
        _ => copy::scan(sources, target),
    };
    let _ = events.send(JobEvent::Scanned {
        conflicts: plan.conflicts.clone(),
    });
    let policy = if plan.conflicts.is_empty() {
        Policy::Skip
    } else {
        match decisions.recv() {
            Ok(Decision::Overwrite) => Policy::Overwrite,
            Ok(Decision::Skip) => Policy::Skip,
            Ok(Decision::Cancel) | Err(_) => {
                return Report {
                    cancelled: true,
                    ..Report::default()
                };
            }
        }
    };

    let mut last: Option<Instant> = None;
    let progress = |p: &Progress| {
        // Throttle, but always send the final update.
        if last.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) || p.files_done == p.files_total {
            last = Some(Instant::now());
            let _ = events.send(JobEvent::Progress(p.clone()));
        }
    };
    match kind {
        JobKind::Copy => copy::execute(&plan, policy, cancel, progress),
        JobKind::Move => copy::move_all(sources, target, &plan, policy, cancel, progress),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Poll until the job reports `Done`, answering conflicts with `decision`.
    fn finish(job: &mut CopyJob, decision: Decision) -> Report {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            for event in job.poll() {
                match event {
                    JobEvent::Scanned { conflicts } if !conflicts.is_empty() => {
                        job.decide(decision)
                    }
                    JobEvent::Done(report) => return report,
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("copy job did not finish");
    }

    #[test]
    fn job_copies_and_asks_on_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("f"), "new").unwrap();

        let mut job = CopyJob::start(
            JobKind::Copy,
            vec![src.join("f")],
            src.clone(),
            dst.clone(),
            None,
        );
        let report = finish(&mut job, Decision::Cancel);
        assert_eq!(report.files, 1);
        assert!(job.progress.is_some());

        fs::write(dst.join("f"), "old").unwrap();
        let mut job = CopyJob::start(
            JobKind::Copy,
            vec![src.join("f")],
            src.clone(),
            dst.clone(),
            None,
        );
        let report = finish(&mut job, Decision::Cancel);
        assert!(report.cancelled);
        assert_eq!(fs::read_to_string(dst.join("f")).unwrap(), "old");

        let mut job = CopyJob::start(
            JobKind::Copy,
            vec![src.join("f")],
            src.clone(),
            dst.clone(),
            None,
        );
        let report = finish(&mut job, Decision::Overwrite);
        assert_eq!(report.files, 1);
        assert_eq!(fs::read_to_string(dst.join("f")).unwrap(), "new");
    }
}
