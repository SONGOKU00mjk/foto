//! Asynchronous thumbnail scheduling: worker pool, visible-first priority,
//! generation-based cancellation, and bounded result delivery.

use super::cache::{ThumbCache, ThumbKey};
use super::decode::{self, DecodedImage};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbId {
    pub path: PathBuf,
    pub bucket: u32,
}

#[derive(Debug, Clone)]
pub struct ThumbResult {
    pub id: ThumbId,
    pub generation: u64,
    pub result: Result<DecodedImage, String>,
    pub from_cache: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// Thumbnails currently visible in the viewport.
    Visible = 0,
    /// Preview/inspect image for the active item. Never cancelled by scrolling.
    Preview = 1,
    /// Small lookahead window around the viewport.
    Lookahead = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    priority: u8,
    seq: u64,
    id: ThumbId,
    generation: u64,
}

impl Ord for Job {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap is a max-heap: lower priority value = higher urgency,
        // and earlier submissions win ties.
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| other.seq.cmp(&self.seq))
            .then_with(|| other.id.path.cmp(&self.id.path))
            .then_with(|| other.id.bucket.cmp(&self.id.bucket))
    }
}

impl PartialOrd for Job {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

type ThumbFn = dyn Fn(&ThumbId) -> Result<DecodedImage, String> + Send + Sync;
type EmitFn = dyn Fn(ThumbResult) + Send + Sync;

struct Shared {
    queue: Mutex<QueueState>,
    available: Condvar,
    min_generation: AtomicU64,
    seq: AtomicU64,
    stop: AtomicBool,
    cache: Arc<ThumbCache>,
    thumb: Arc<ThumbFn>,
    emit: Arc<EmitFn>,
}

struct QueueState {
    heap: BinaryHeap<Job>,
    /// Current queued job per thumbnail. A newer request replaces the entry;
    /// workers skip heap entries whose seq is no longer the current one.
    queued: HashMap<ThumbId, Job>,
    /// Jobs currently being decoded. Running jobs are never cancelled and
    /// still deliver their result, so later requests are deduplicated.
    running: HashSet<ThumbId>,
}

pub struct ThumbScheduler {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl ThumbScheduler {
    pub fn new(cache: Arc<ThumbCache>, emit: Arc<EmitFn>, max_workers: usize) -> Self {
        let cache_for_decode = cache.clone();
        let thumb: Arc<ThumbFn> = Arc::new(move |id: &ThumbId| {
            let key = ThumbKey::for_path(&id.path, id.bucket)
                .map_err(|e| format!("cannot read metadata: {e}"))?;
            if let Some(cached) = cache_for_decode.load(&key) {
                return Ok(cached);
            }
            let image = decode::decode_file_fit(&id.path, id.bucket, id.bucket)?;
            let _ = cache_for_decode.store(&key, &image);
            Ok(image)
        });
        Self::with_thumb_fn(cache, emit, max_workers, thumb)
    }

    pub fn with_thumb_fn(
        cache: Arc<ThumbCache>,
        emit: Arc<EmitFn>,
        max_workers: usize,
        thumb: Arc<ThumbFn>,
    ) -> Self {
        let workers = max_workers.max(1);
        let shared = Arc::new(Shared {
            queue: Mutex::new(QueueState {
                heap: BinaryHeap::new(),
                queued: HashMap::new(),
                running: HashSet::new(),
            }),
            available: Condvar::new(),
            min_generation: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            cache,
            thumb,
            emit,
        });
        let mut handles = Vec::new();
        for _ in 0..workers {
            let shared = shared.clone();
            handles.push(std::thread::spawn(move || worker_loop(shared)));
        }
        ThumbScheduler {
            shared,
            workers: handles,
        }
    }

    pub fn cache(&self) -> Arc<ThumbCache> {
        self.shared.cache.clone()
    }

    /// Advance the viewport generation. Queued visible/lookahead work from
    /// older generations is dropped by workers without decoding.
    pub fn advance_generation(&self) -> u64 {
        let next = self
            .shared
            .min_generation
            .fetch_add(1, AtomicOrdering::SeqCst)
            + 1;
        self.shared.available.notify_all();
        next
    }

    pub fn current_generation(&self) -> u64 {
        self.shared.min_generation.load(AtomicOrdering::SeqCst)
    }

    /// Queue a thumbnail decode. Preview jobs are never dropped as stale.
    pub fn request(&self, id: ThumbId, generation: u64, priority: Priority) {
        let mut state = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        if state.running.contains(&id) {
            return;
        }
        if let Some(existing) = state.queued.get(&id) {
            // Preview work is never cancelled by viewport changes; do not let
            // a visible/lookahead request downgrade it. Any other queued job
            // is superseded by the newer request, whose seq makes the old heap
            // entry stale.
            if existing.priority == Priority::Preview as u8 && priority != Priority::Preview {
                return;
            }
        }
        let seq = self.shared.seq.fetch_add(1, AtomicOrdering::Relaxed);
        let job = Job {
            priority: priority as u8,
            seq,
            id: id.clone(),
            generation,
        };
        state.queued.insert(id, job.clone());
        state.heap.push(job);
        drop(state);
        self.shared.available.notify_one();
    }

    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        self.shared.stop.store(true, AtomicOrdering::SeqCst);
        self.shared.available.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for ThumbScheduler {
    fn drop(&mut self) {
        if !self.workers.is_empty() {
            self.stop_and_join();
        }
    }
}

fn worker_loop(shared: Arc<Shared>) {
    loop {
        let job = {
            let mut state = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if shared.stop.load(AtomicOrdering::SeqCst) {
                    return;
                }
                if let Some(job) = state.heap.pop() {
                    // Skip superseded entries; only the latest queued job for
                    // an id may decode.
                    if state
                        .queued
                        .get(&job.id)
                        .is_none_or(|current| current.seq != job.seq)
                    {
                        continue;
                    }
                    let min_generation = shared.min_generation.load(AtomicOrdering::SeqCst);
                    if job.priority != Priority::Preview as u8 && job.generation < min_generation {
                        state.queued.remove(&job.id);
                        continue;
                    }
                    state.queued.remove(&job.id);
                    state.running.insert(job.id.clone());
                    break job;
                }
                state = shared
                    .available
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
        };
        if shared.stop.load(AtomicOrdering::SeqCst) {
            return;
        }
        let result = (shared.thumb)(&job.id);
        {
            let mut state = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            state.running.remove(&job.id);
        }
        (shared.emit)(ThumbResult {
            id: job.id,
            generation: job.generation,
            result,
            from_cache: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::decode::DecodedImage;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    type Gate = Arc<(Mutex<bool>, Condvar)>;

    fn temp_cache() -> Arc<ThumbCache> {
        let n = COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir = crate::test_root().join(format!("foto-sched-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Arc::new(ThumbCache::new(
            dir.join("thumbs"),
            10 * 1024 * 1024,
            Duration::from_secs(3600),
        ))
    }

    fn collect(rx: &mpsc::Receiver<ThumbResult>, count: usize) -> Vec<ThumbResult> {
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while out.len() < count && Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(result) => out.push(result),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        out
    }

    #[test]
    fn decodes_real_files_through_workers() {
        let cache = temp_cache();
        let dir = cache.dir().parent().unwrap().to_path_buf();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sched.png");
        let img = image::RgbaImage::from_pixel(64, 32, image::Rgba([10, 20, 30, 255]));
        img.save(&path).unwrap();
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::new(
            cache.clone(),
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            2,
        );
        let id = ThumbId {
            path: path.clone(),
            bucket: 128,
        };
        scheduler.request(
            id.clone(),
            scheduler.current_generation(),
            Priority::Visible,
        );
        let results = collect(&rx, 1);
        assert_eq!(results.len(), 1);
        let result = &results[0];
        assert_eq!(result.id, id);
        let decoded = result.result.as_ref().unwrap();
        assert_eq!((decoded.width, decoded.height), (64, 32));
        assert_eq!(&decoded.rgba[..4], &[10, 20, 30, 255]);
        // Second request should come from the persistent cache.
        scheduler.request(
            id.clone(),
            scheduler.current_generation(),
            Priority::Visible,
        );
        let second = collect(&rx, 1);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].result.as_ref().unwrap(), decoded);
        drop(scheduler);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deduplicates_identical_inflight_requests() {
        let cache = temp_cache();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let started = Arc::new(AtomicUsize::new(0));
        let gate_for_thumb = gate.clone();
        let started_for_thumb = started.clone();
        let thumb: Arc<ThumbFn> = Arc::new(move |_| {
            started_for_thumb.fetch_add(1, AtomicOrdering::SeqCst);
            let (lock, cvar) = &*gate_for_thumb;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cvar.wait(open).unwrap();
            }
            Ok(DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
                source_width: 1,
                source_height: 1,
            })
        });
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::with_thumb_fn(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            2,
            thumb,
        );
        let id = ThumbId {
            path: PathBuf::from("/tmp/one.png"),
            bucket: 64,
        };
        scheduler.request(id.clone(), 0, Priority::Visible);
        scheduler.request(id.clone(), 0, Priority::Visible);
        scheduler.request(id.clone(), 0, Priority::Visible);
        // Release the gate after the worker starts waiting.
        std::thread::sleep(Duration::from_millis(50));
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
        let results = collect(&rx, 1);
        assert_eq!(results.len(), 1);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(started.load(AtomicOrdering::SeqCst), 1);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn visible_jobs_run_before_lookahead() {
        let cache = temp_cache();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let order: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
        let gate_for_thumb = gate.clone();
        let order_for_thumb = order.clone();
        let thumb: Arc<ThumbFn> = Arc::new(move |id| {
            let (lock, cvar) = &*gate_for_thumb;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cvar.wait(open).unwrap();
            }
            order_for_thumb.lock().unwrap().push(id.path.clone());
            Ok(DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
                source_width: 1,
                source_height: 1,
            })
        });
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::with_thumb_fn(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
            thumb,
        );
        for (name, priority) in [
            ("look.png", Priority::Lookahead),
            ("visible.png", Priority::Visible),
        ] {
            scheduler.request(
                ThumbId {
                    path: PathBuf::from(name),
                    bucket: 64,
                },
                0,
                priority,
            );
        }
        std::thread::sleep(Duration::from_millis(50));
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
        let results = collect(&rx, 2);
        assert_eq!(results.len(), 2);
        assert_eq!(
            *order.lock().unwrap(),
            vec![PathBuf::from("visible.png"), PathBuf::from("look.png")]
        );
    }

    #[test]
    fn stale_generation_jobs_are_skipped_but_preview_survives() {
        let cache = temp_cache();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let started: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let gate_for_thumb = gate.clone();
        let started_for_thumb = started.clone();
        let thumb: Arc<ThumbFn> = Arc::new(move |id| {
            started_for_thumb
                .lock()
                .unwrap()
                .push(id.path.to_string_lossy().into_owned());
            let (lock, cvar) = &*gate_for_thumb;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cvar.wait(open).unwrap();
            }
            Ok(DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
                source_width: 1,
                source_height: 1,
            })
        });
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::with_thumb_fn(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
            thumb,
        );
        // Occupy the single worker with a preview job.
        scheduler.request(
            ThumbId {
                path: PathBuf::from("preview.png"),
                bucket: 64,
            },
            0,
            Priority::Preview,
        );
        // Wait until the worker is definitely blocked inside that preview
        // decode before queueing the other jobs.
        let wait_until = Instant::now() + Duration::from_secs(2);
        while !started.lock().unwrap().iter().any(|p| p == "preview.png")
            && Instant::now() < wait_until
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Queue stale visible work plus a fresh preview.
        scheduler.request(
            ThumbId {
                path: PathBuf::from("stale.png"),
                bucket: 64,
            },
            0,
            Priority::Visible,
        );
        scheduler.request(
            ThumbId {
                path: PathBuf::from("preview2.png"),
                bucket: 64,
            },
            99,
            Priority::Preview,
        );
        scheduler.request(
            ThumbId {
                path: PathBuf::from("fresh.png"),
                bucket: 64,
            },
            5,
            Priority::Visible,
        );
        std::thread::sleep(Duration::from_millis(50));
        scheduler.advance_generation();
        schedule_hack_wait();
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
        let results = collect(&rx, 3);
        let names: Vec<String> = results
            .iter()
            .map(|r| r.id.path.to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"preview.png".to_string()));
        assert!(names.contains(&"preview2.png".to_string()));
        assert!(names.contains(&"fresh.png".to_string()));
        assert!(!started.lock().unwrap().contains(&"stale.png".to_string()));
        drop(results);
        assert!(rx.try_recv().is_err());
    }

    fn schedule_hack_wait() {
        std::thread::sleep(Duration::from_millis(50));
    }

    /// Gate + recording thumb fn shared by the replacement tests below.
    fn gated_thumb() -> (Gate, Arc<Mutex<Vec<PathBuf>>>, Arc<ThumbFn>) {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let started: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
        let gate_for_thumb = gate.clone();
        let started_for_thumb = started.clone();
        let thumb: Arc<ThumbFn> = Arc::new(move |id| {
            started_for_thumb.lock().unwrap().push(id.path.clone());
            let (lock, cvar) = &*gate_for_thumb;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cvar.wait(open).unwrap();
            }
            Ok(DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
                source_width: 1,
                source_height: 1,
            })
        });
        (gate, started, thumb)
    }

    fn wait_for_started(started: &Arc<Mutex<Vec<PathBuf>>>, name: &str) {
        let wait_until = Instant::now() + Duration::from_secs(2);
        while !started
            .lock()
            .unwrap()
            .iter()
            .any(|path| path == Path::new(name))
            && Instant::now() < wait_until
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(started.lock().unwrap().iter().any(|path| path == name));
    }

    #[test]
    fn newer_request_replaces_queued_stale_job_after_generation_bump() {
        let cache = temp_cache();
        let (gate, started, thumb) = gated_thumb();
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::with_thumb_fn(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
            thumb,
        );
        let blocker = ThumbId {
            path: PathBuf::from("blocker.png"),
            bucket: 64,
        };
        // Occupy the single worker so the target job stays queued.
        scheduler.request(blocker.clone(), 0, Priority::Preview);
        wait_for_started(&started, "blocker.png");

        let target = ThumbId {
            path: PathBuf::from("target.png"),
            bucket: 64,
        };
        scheduler.request(target.clone(), 0, Priority::Visible);
        // Bump the generation, then re-request the same id for the new
        // generation. The queued stale job must be replaced, not deduplicated.
        let generation = scheduler.advance_generation();
        assert_eq!(generation, 1);
        scheduler.request(target.clone(), generation, Priority::Visible);

        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
        let results = collect(&rx, 2);
        assert_eq!(results.len(), 2);
        let target_result = results
            .iter()
            .find(|result| result.id == target)
            .expect("target should decode after replacement");
        assert_eq!(target_result.generation, generation);
        assert!(target_result.result.is_ok());
        assert_eq!(
            started
                .lock()
                .unwrap()
                .iter()
                .filter(|path| path.as_path() == Path::new("target.png"))
                .count(),
            1,
            "superseded queued job must not decode"
        );
        drop(results);
        assert!(rx.try_recv().is_err());
        scheduler.shutdown();
    }

    #[test]
    fn running_job_still_delivers_after_generation_bump() {
        let cache = temp_cache();
        let (gate, started, thumb) = gated_thumb();
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::with_thumb_fn(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
            thumb,
        );
        let target = ThumbId {
            path: PathBuf::from("running.png"),
            bucket: 64,
        };
        scheduler.request(target.clone(), 0, Priority::Visible);
        wait_for_started(&started, "running.png");
        // The job is already running when the generation advances; a new
        // request is deduplicated and the running job still delivers.
        let generation = scheduler.advance_generation();
        scheduler.request(target.clone(), generation, Priority::Visible);
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
        let results = collect(&rx, 1);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, target);
        assert_eq!(results[0].generation, 0);
        assert!(results[0].result.is_ok());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            started
                .lock()
                .unwrap()
                .iter()
                .filter(|path| path.as_path() == Path::new("running.png"))
                .count(),
            1,
            "running job must not be decoded twice"
        );
        assert!(rx.try_recv().is_err());
        scheduler.shutdown();
    }
}
