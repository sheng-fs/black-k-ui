//! System telemetry sampler.
//!
//! A dedicated thread refreshes sysinfo once per second and pushes snapshots
//! through a channel; the render loop only reads the latest value, so sampling
//! never blocks a frame.

use std::collections::VecDeque;
use std::ffi::CStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use sysinfo::{Networks, ProcessesToUpdate, System};

use crate::core::metrics::{MetricsSnapshot, ProcessRow};

const HISTORY: usize = 90;

pub struct Telemetry {
    rx: Receiver<MetricsSnapshot>,
    latest: MetricsSnapshot,
    stop: Arc<AtomicBool>,
}

impl Telemetry {
    pub fn start() -> Self {
        let (kernel, host) = uname();
        let latest = MetricsSnapshot {
            kernel,
            host,
            os: os_pretty_name(),
            ..Default::default()
        };

        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        thread::spawn(move || sampler(tx, thread_stop));

        Self { rx, latest, stop }
    }

    /// Drains the channel; returns true when a new snapshot arrived.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(snapshot) = self.rx.try_recv() {
            self.latest = snapshot;
            changed = true;
        }
        changed
    }

    pub fn latest(&self) -> &MetricsSnapshot {
        &self.latest
    }
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn sampler(tx: Sender<MetricsSnapshot>, stop: Arc<AtomicBool>) {
    let Ok(mut sys) = System::new() else {
        return;
    };
    sys.refresh_cpu_all();
    sys.refresh_memory();

    let mut networks = Networks::new_with_refreshed_list().ok();
    let mut rx_history: VecDeque<f32> = (0..HISTORY).map(|_| 0.0).collect();
    let mut tx_history: VecDeque<f32> = (0..HISTORY).map(|_| 0.0).collect();
    let mut cpu_history: VecDeque<f32> = (0..HISTORY).map(|_| 0.0).collect();
    let (kernel, host) = uname();
    let os = os_pretty_name();
    let cpu_brand = sys
        .cpus()
        .first()
        .map(|cpu| cpu.brand().to_string())
        .unwrap_or_else(|| String::from("unknown cpu"));

    // First CPU delta needs a short interval to become meaningful.
    thread::sleep(Duration::from_millis(600));
    let mut last = Instant::now();

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }

        sys.refresh_cpu_usage();
        sys.refresh_memory();

        let elapsed = last.elapsed().as_secs_f32().max(0.05);
        last = Instant::now();

        let mut rx_bytes = 0u64;
        let mut tx_bytes = 0u64;
        if let Some(nets) = networks.as_mut() {
            nets.refresh(true);
            for data in nets.values() {
                rx_bytes += data.received();
                tx_bytes += data.transmitted();
            }
        }
        let rx_rate = rx_bytes as f32 / elapsed;
        let tx_rate = tx_bytes as f32 / elapsed;
        push_history(&mut rx_history, rx_rate);
        push_history(&mut tx_history, tx_rate);

        let cpu_per_core: Vec<f32> = sys.cpus().iter().map(|cpu| cpu.usage()).collect();
        let cpu_avg = sys.global_cpu_usage();
        push_history(&mut cpu_history, cpu_avg);

        sys.refresh_processes(ProcessesToUpdate::All, true);
        let mut process_rows: Vec<ProcessRow> = sys
            .processes()
            .values()
            .map(|process| ProcessRow {
                pid: process.pid().as_u32(),
                name: process.name().to_string_lossy().into_owned(),
                cpu: process.cpu_usage(),
                mem: process.memory(),
            })
            .collect();
        process_rows.sort_by(|a, b| {
            b.cpu
                .partial_cmp(&a.cpu)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.mem.cmp(&a.mem))
        });
        process_rows.truncate(60);

        let load = System::load_average()
            .map(|avg| [avg.one, avg.five, avg.fifteen])
            .unwrap_or([0.0; 3]);

        let snapshot = MetricsSnapshot {
            cpu_per_core,
            cpu_avg,
            cpu_hist: cpu_history.iter().copied().collect(),
            mem_used: sys.used_memory(),
            mem_total: sys.total_memory().max(1),
            swap_used: sys.used_swap(),
            swap_total: sys.total_swap(),
            load,
            uptime: System::uptime().unwrap_or(0),
            processes: process_count(),
            process_rows,
            net_rx: rx_rate,
            net_tx: tx_rate,
            net_rx_hist: rx_history.iter().copied().collect(),
            net_tx_hist: tx_history.iter().copied().collect(),
            kernel: kernel.clone(),
            host: host.clone(),
            os: os.clone(),
            cpu_brand: cpu_brand.clone(),
        };

        if tx.send(snapshot).is_err() {
            break;
        }

        thread::sleep(Duration::from_millis(900));
    }
}

fn push_history(buffer: &mut VecDeque<f32>, value: f32) {
    if buffer.len() >= HISTORY {
        buffer.pop_front();
    }
    buffer.push_back(value);
}

fn uname() -> (String, String) {
    unsafe {
        let mut uts: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut uts) == 0 {
            let kernel = CStr::from_ptr(uts.release.as_ptr())
                .to_string_lossy()
                .into_owned();
            let host = CStr::from_ptr(uts.nodename.as_ptr())
                .to_string_lossy()
                .into_owned();
            (kernel, host)
        } else {
            (String::from("unknown"), String::from("blackk"))
        }
    }
}

fn os_pretty_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|content| {
            content.lines().find_map(|line| {
                line.strip_prefix("PRETTY_NAME=")
                    .map(|value| value.trim_matches('"').to_string())
            })
        })
        .unwrap_or_else(|| String::from("Linux"))
}

fn process_count() -> usize {
    std::fs::read_dir("/proc")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .chars()
                        .all(|ch| ch.is_ascii_digit())
                })
                .count()
        })
        .unwrap_or(0)
}
