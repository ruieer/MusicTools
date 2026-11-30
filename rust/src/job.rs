//! Фоновый запуск внешних программ со стримингом вывода в лог окна.

use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{
    Arc, Mutex,
    mpsc::{Receiver, Sender, channel},
};

use crate::env;
use crate::i18n::t;

pub enum Event {
    Line(String),
    Done(i32),
}

/// Построчное чтение stdout/stderr дочернего процесса.
fn read_stream<R: std::io::Read + Send + 'static>(
    stream: R,
    tx: Sender<Event>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(stream).split(b'\n').map_while(Result::ok) {
            let text = String::from_utf8_lossy(&line).trim_end().to_string();
            if !text.is_empty() && tx.send(Event::Line(text)).is_err() {
                return;
            }
        }
    })
}

pub struct Job {
    rx: Receiver<Event>,
    running: bool,
    cancelled: Arc<AtomicBool>,
    child_id: Arc<Mutex<Option<u32>>>,
}

impl Job {
    /// Запускает команду в отдельном потоке; вывод построчно приходит в `Job`.
    pub fn spawn(program: &str, args: Vec<String>, cwd: std::path::PathBuf) -> Job {
        let (tx, rx) = channel::<Event>();
        let program = program.to_string();
        let cancelled = Arc::new(AtomicBool::new(false));
        let child_id = Arc::new(Mutex::new(None));
        let worker_cancel = cancelled.clone();
        let worker_child = child_id.clone();
        std::thread::spawn(move || {
            if worker_cancel.load(Ordering::SeqCst) {
                let _ = tx.send(Event::Done(-1));
                return;
            }
            let mut cmd = env::command(&program);
            cmd.args(args)
                .current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = match cmd.spawn() {
                Ok(child) => child,
                Err(ex) => {
                    let _ = tx.send(Event::Line(format!(
                        "{} {program}: {ex}",
                        t("не удалось запустить", "could not start")
                    )));
                    let _ = tx.send(Event::Done(-1));
                    return;
                }
            };
            *worker_child
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(child.id());
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let mut readers = Vec::new();
            if let Some(out) = stdout {
                readers.push(read_stream(out, tx.clone()));
            }
            if let Some(err) = stderr {
                readers.push(read_stream(err, tx.clone()));
            }
            for reader in readers {
                let _ = reader.join();
            }
            let code = child
                .wait()
                .ok()
                .and_then(|status| status.code())
                .unwrap_or(-1);
            *worker_child
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = None;
            let _ = tx.send(Event::Done(code));
        });
        Job {
            rx,
            running: true,
            cancelled,
            child_id,
        }
    }

    /// Своя фоновая задача (без внешней программы): получает канал и возвращает код.
    pub fn work<F>(task: F) -> Job
    where
        F: FnOnce(&Sender<Event>) -> i32 + Send + 'static,
    {
        let (tx, rx) = channel::<Event>();
        std::thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| task(&tx)));
            match result {
                Ok(code) => {
                    let _ = tx.send(Event::Done(code));
                }
                Err(payload) => {
                    let message = payload
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| payload.downcast_ref::<&str>().copied())
                        .unwrap_or(t("неизвестная внутренняя ошибка", "unknown internal error"));
                    let _ = tx.send(Event::Line(format!(
                        "{}: {message}",
                        t("Внутренняя ошибка задачи", "Task failed")
                    )));
                    let _ = tx.send(Event::Done(1));
                }
            }
        });
        Job {
            rx,
            running: true,
            cancelled: Arc::new(AtomicBool::new(false)),
            child_id: Arc::new(Mutex::new(None)),
        }
    }

    /// Останавливает внешний процесс вместе с дочерними процессами.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let Some(pid) = self
            .child_id
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
        else {
            return;
        };
        #[cfg(windows)]
        {
            let _ = env::command("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
        }
    }

    pub fn has_child(&self) -> bool {
        self.child_id
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .is_some()
    }

    /// Неблокирующее чтение накопившихся событий; возвращает код выхода, если работа кончилась.
    pub fn poll(&mut self) -> (Vec<String>, Option<i32>) {
        let mut lines = Vec::new();
        let mut code = None;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Line(text) => lines.push(text),
                Event::Done(status) => {
                    code = Some(status);
                    self.running = false;
                }
            }
        }
        (lines, code)
    }

    pub fn is_running(&self) -> bool {
        self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_finishes_job_with_error_instead_of_hanging_ui() {
        let mut job = Job::work(|_| panic!("test panic"));
        let (lines, code) = loop {
            let (lines, code) = job.poll();
            if code.is_some() {
                break (lines, code);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(code, Some(1));
        assert!(lines.iter().any(|line| line.contains("test panic")));
    }
}
