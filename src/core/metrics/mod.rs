#[derive(Clone, Debug)]
pub struct ProcessRow {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub mem: u64,
}

#[derive(Clone, Debug)]
pub struct MetricsSnapshot {
    pub cpu_per_core: Vec<f32>,
    pub cpu_avg: f32,
    pub cpu_hist: Vec<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub load: [f64; 3],
    pub uptime: u64,
    pub processes: usize,
    pub process_rows: Vec<ProcessRow>,
    pub net_rx: f32,
    pub net_tx: f32,
    pub net_rx_hist: Vec<f32>,
    pub net_tx_hist: Vec<f32>,
    pub kernel: String,
    pub host: String,
    pub os: String,
    pub cpu_brand: String,
}

impl Default for MetricsSnapshot {
    fn default() -> Self {
        Self {
            cpu_per_core: Vec::new(),
            cpu_avg: 0.0,
            cpu_hist: Vec::new(),
            mem_used: 0,
            mem_total: 1,
            swap_used: 0,
            swap_total: 0,
            load: [0.0; 3],
            uptime: 0,
            processes: 0,
            process_rows: Vec::new(),
            net_rx: 0.0,
            net_tx: 0.0,
            net_rx_hist: Vec::new(),
            net_tx_hist: Vec::new(),
            kernel: String::from("unknown"),
            host: String::from("blackk"),
            os: String::from("Kali GNU/Linux"),
            cpu_brand: String::from("unknown cpu"),
        }
    }
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn human_rate(bytes_per_second: f32) -> String {
    human_bytes(bytes_per_second.max(0.0) as u64) + "/s"
}
