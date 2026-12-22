//! watch — FSEvents-наблюдение за корнем проекта (крейт notify,
//! на macOS — FSEvents backend) с дебаунсом; при изменениях вызывающий
//! (демон brain-rt) выполняет пофайловый инкремент графа и
//! дельту текст-индекса.
//!
//! Дизайн: spawn(root, on_change) — отдельный поток; события копятся
//! debounce-окном (400 мс после ПОСЛЕДНЕГО события — копить правки
//! пачкой), затем один вызов on_change(пути). Остановка — Drop хэндла
//! (или stop-канал), поток живёт максимум ещё 250 мс.

use notify::Watcher;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::error::{Error, Result};

/// Дебаунс: окно тишины после последнего события.
const DEBOUNCE: Duration = Duration::from_millis(400);
/// Период опроса stop-канала / дедлайна.
const TICK: Duration = Duration::from_millis(100);

/// Статистика watch (живёт в Arc — читается из /health, пишется из
/// потоков вотчера и колбэка демона).
#[derive(Default)]
pub struct WatchStats {
    pub events: u64,
    pub rebuilds: u64,
    pub errors: u64,
    pub last_event_ms: Option<u64>,
    pub last_rebuild_ms: Option<u64>,
    pub last_rebuild_ms_dur: Option<u64>,
    pub last_error: Option<String>,
}

impl WatchStats {
    pub fn status_json(&self, root: &str) -> Value {
        json!({
            "active": true,
            "root": root,
            "events": self.events,
            "rebuilds": self.rebuilds,
            "errors": self.errors,
            "last_event_ms": self.last_event_ms,
            "last_rebuild_ms": self.last_rebuild_ms,
            "last_rebuild_dur_ms": self.last_rebuild_ms_dur,
            "last_error": self.last_error,
        })
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Хэндл вотчера: Drop останавливает поток.
pub struct WatchHandle {
    pub root: PathBuf,
    pub stats: Arc<Mutex<WatchStats>>,
    stop: Sender<()>,
}

impl WatchHandle {
    pub fn status_json(&self) -> Value {
        let st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
        st.status_json(&self.root.display().to_string())
    }
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

/// Запустить FSEvents-вотчер на root (рекурсивно). on_change вызывается
/// ОДИН раз на пачку событий (дебаунс) с путями изменённых файлов.
pub fn spawn(
    root: PathBuf,
    on_change: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> Result<WatchHandle> {
    let (ev_tx, ev_rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = ev_tx.send(res);
    })
    .map_err(|e| Error::io(format!("notify watcher: {e}")))?;
    watcher
        .watch(&root, notify::RecursiveMode::Recursive)
        .map_err(|e| Error::io(format!("watch {}: {e}", root.display())))?;
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let stats: Arc<Mutex<WatchStats>> = Arc::new(Mutex::new(WatchStats::default()));
    let stats_t = stats.clone();

    std::thread::Builder::new()
        .name("brain-rt-watch".into())
        .spawn(move || {
            // watcher держим в потоке (drop = снятие подписки)
            let _watcher = watcher;
            let mut pending: Vec<PathBuf> = Vec::new();
            let mut deadline: Option<std::time::Instant> = None;
            loop {
                // stop?
                if stop_rx.recv_timeout(TICK).is_ok() {
                    break;
                }
                match ev_rx.recv_timeout(TICK) {
                    Ok(Ok(event)) => {
                        let mut st = stats_t.lock().unwrap_or_else(|e| e.into_inner());
                        st.events += 1;
                        st.last_event_ms = Some(now_ms());
                        for p in event.paths {
                            if !pending.contains(&p) {
                                pending.push(p);
                            }
                        }
                        deadline = Some(std::time::Instant::now() + DEBOUNCE);
                    }
                    Ok(Err(e)) => {
                        let mut st = stats_t.lock().unwrap_or_else(|e| e.into_inner());
                        st.errors += 1;
                        st.last_error = Some(format!("{e}"));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                // дебаунс истёк — огонь
                if let Some(dl) = deadline
                    && std::time::Instant::now() >= dl
                    && !pending.is_empty()
                {
                    let paths = std::mem::take(&mut pending);
                    deadline = None;
                    on_change(paths);
                }
            }
        })
        .map_err(|e| Error::io(format!("watch thread: {e}")))?;

    Ok(WatchHandle {
        root,
        stats,
        stop: stop_tx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// tmp-файл: создание+изменение → ОДИН выстрел on_change с путём,
    /// в пределах ~3 с; Drop останавливает поток.
    #[test]
    fn watch_fires_on_change_and_stops() {
        let dir = std::env::temp_dir().join(format!(
            "brain-rt-watch-t-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
        let (h2, s2) = (hits.clone(), seen.clone());
        let root = dir.clone();
        let handle = spawn(dir.clone(), move |paths| {
            h2.fetch_add(1, Ordering::SeqCst);
            s2.lock().unwrap().extend(paths);
            let _ = &root;
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(300)); // подписка устаканилась
        std::fs::write(dir.join("a.txt"), "hello").unwrap();
        let fired = {
            let dl = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < dl {
                if hits.load(Ordering::SeqCst) > 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            hits.load(Ordering::SeqCst) > 0
        };
        assert!(fired, "on_change не выстрелел за 5 с");
        let paths = seen.lock().unwrap().clone();
        assert!(paths.iter().any(|p| p.ends_with("a.txt")), "{paths:?}");
        {
            let st = handle.stats.lock().unwrap();
            assert!(st.events >= 1);
            assert_eq!(st.errors, 0);
        }
        drop(handle);
        std::thread::sleep(Duration::from_millis(400));
        std::fs::write(dir.join("a.txt"), "again").unwrap();
        std::thread::sleep(Duration::from_millis(800));
        // после Drop колбэк не зовётся (поток остановлен)
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "после Drop вотчер должен молчать"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
