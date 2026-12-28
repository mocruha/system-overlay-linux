//! Zero-spawn hardware sensor collectors using persistent open file descriptors.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct Metrics {
    pub gpu_pct: Option<u64>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub cpu_pct: Option<f64>,
    pub ram_used: Option<u64>,
    pub ram_total: Option<u64>,
    pub ssd_read_bps: Option<f64>,
    pub ssd_write_bps: Option<f64>,
    pub ssd_busy_pct: Option<f64>,
}

struct CpuPrev {
    total: u64,
    idle: u64,
}

struct DiskPrev {
    sectors_read: u64,
    sectors_written: u64,
    io_ticks_ms: u64,
}

pub struct Sensors {
    gpu_busy_file: Option<File>,
    vram_used_file: Option<File>,
    vram_total: Option<u64>,
    proc_stat_file: Option<File>,
    proc_meminfo_file: Option<File>,
    proc_diskstats_file: Option<File>,
    disk_name: Option<String>,
    buf: String,
    prev_time: Option<Instant>,
    prev_cpu: Option<CpuPrev>,
    prev_disk: Option<DiskPrev>,
}

impl Sensors {
    pub fn new(disk_override: Option<&str>) -> Self {
        let gpu_dir = find_amdgpu_dir();
        let gpu_busy_file = gpu_dir
            .as_ref()
            .and_then(|d| File::open(d.join("gpu_busy_percent")).ok());
        let vram_used_file = gpu_dir
            .as_ref()
            .and_then(|d| File::open(d.join("mem_info_vram_used")).ok());
        let vram_total = gpu_dir
            .as_ref()
            .and_then(|d| fs::read_to_string(d.join("mem_info_vram_total")).ok())
            .and_then(|s| s.trim().parse::<u64>().ok());

        let disk_name = disk_override
            .map(|s| s.to_string())
            .or_else(detect_system_disk);

        Self {
            gpu_busy_file,
            vram_used_file,
            vram_total,
            proc_stat_file: File::open("/proc/stat").ok(),
            proc_meminfo_file: File::open("/proc/meminfo").ok(),
            proc_diskstats_file: File::open("/proc/diskstats").ok(),
            disk_name,
            buf: String::with_capacity(4096),
            prev_time: None,
            prev_cpu: None,
            prev_disk: None,
        }
    }

    pub fn disk_name(&self) -> Option<&str> {
        self.disk_name.as_deref()
    }

    pub fn sample(&mut self) -> Metrics {
        let now = Instant::now();
        let dt_sec = self.prev_time.map(|t| now.duration_since(t).as_secs_f64());

        let gpu_pct = read_u64_from_file(&mut self.gpu_busy_file, &mut self.buf);
        let vram_used = read_u64_from_file(&mut self.vram_used_file, &mut self.buf);

        let (ram_used, ram_total) = read_meminfo(&mut self.proc_meminfo_file, &mut self.buf);

        let cpu_pct = if let Some(cur) = read_cpu_stat(&mut self.proc_stat_file, &mut self.buf) {
            let pct = self.prev_cpu.as_ref().and_then(|prev| {
                let d_total = cur.total.saturating_sub(prev.total);
                let d_idle = cur.idle.saturating_sub(prev.idle);
                if d_total == 0 {
                    None
                } else {
                    Some(((d_total.saturating_sub(d_idle)) as f64 / d_total as f64) * 100.0)
                }
            });
            self.prev_cpu = Some(cur);
            pct
        } else {
            None
        };

        let (ssd_read_bps, ssd_write_bps, ssd_busy_pct) =
            if let (Some(disk_name), Some(cur)) = (
                self.disk_name.as_deref(),
                self.disk_name
                    .as_deref()
                    .and_then(|name| read_diskstats(&mut self.proc_diskstats_file, &mut self.buf, name)),
            ) {
                let _ = disk_name;
                let res = match (self.prev_disk.as_ref(), dt_sec) {
                    (Some(prev), Some(dt)) if dt > 0.0 => {
                        let dr = cur.sectors_read.saturating_sub(prev.sectors_read) as f64 * 512.0;
                        let dw = cur.sectors_written.saturating_sub(prev.sectors_written) as f64 * 512.0;
                        let di = cur.io_ticks_ms.saturating_sub(prev.io_ticks_ms) as f64;
                        let busy = ((di / (dt * 1000.0)) * 100.0).clamp(0.0, 100.0);
                        (Some(dr / dt), Some(dw / dt), Some(busy))
                    }
                    _ => (None, None, None),
                };
                self.prev_disk = Some(cur);
                res
            } else {
                (None, None, None)
            };

        self.prev_time = Some(now);

        Metrics {
            gpu_pct,
            vram_used,
            vram_total: self.vram_total,
            cpu_pct,
            ram_used,
            ram_total,
            ssd_read_bps,
            ssd_write_bps,
            ssd_busy_pct,
        }
    }
}

fn read_all_rewind(file_opt: &mut Option<File>, buf: &mut String) -> bool {
    let Some(file) = file_opt.as_mut() else {
        return false;
    };
    if file.seek(SeekFrom::Start(0)).is_err() {
        return false;
    }
    buf.clear();
    file.read_to_string(buf).is_ok()
}

fn read_u64_from_file(file_opt: &mut Option<File>, buf: &mut String) -> Option<u64> {
    if !read_all_rewind(file_opt, buf) {
        return None;
    }
    buf.trim().parse::<u64>().ok()
}

fn read_cpu_stat(file_opt: &mut Option<File>, buf: &mut String) -> Option<CpuPrev> {
    if !read_all_rewind(file_opt, buf) {
        return None;
    }
    let line = buf.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let mut vals = [0u64; 8];
    let mut count = 0;
    for (i, p) in parts.take(8).enumerate() {
        vals[i] = p.parse().ok()?;
        count += 1;
    }
    if count < 4 {
        return None;
    }
    let total: u64 = vals[..count].iter().sum();
    let idle = vals[3] + if count > 4 { vals[4] } else { 0 }; // idle + iowait
    Some(CpuPrev { total, idle })
}

fn read_meminfo(file_opt: &mut Option<File>, buf: &mut String) -> (Option<u64>, Option<u64>) {
    if !read_all_rewind(file_opt, buf) {
        return (None, None);
    }
    let mut total_kib = None;
    let mut avail_kib = None;
    for line in buf.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kib = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kib = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok());
        }
        if total_kib.is_some() && avail_kib.is_some() {
            break;
        }
    }
    match (total_kib, avail_kib) {
        (Some(t), Some(a)) => (Some(t.saturating_sub(a) * 1024), Some(t * 1024)),
        (Some(t), None) => (None, Some(t * 1024)),
        _ => (None, None),
    }
}

fn read_diskstats(file_opt: &mut Option<File>, buf: &mut String, disk_name: &str) -> Option<DiskPrev> {
    if !read_all_rewind(file_opt, buf) {
        return None;
    }
    for line in buf.lines() {
        let mut fields = line.split_whitespace();
        let _major = fields.next()?;
        let _minor = fields.next()?;
        let name = fields.next()?;
        if name != disk_name {
            continue;
        }
        let rest: Vec<&str> = fields.collect();
        // After name (field 3):
        // index 2 => field 6 (sectors read)
        // index 6 => field 10 (sectors written)
        // index 9 => field 13 (io_ticks ms)
        if rest.len() < 10 {
            return None;
        }
        let sectors_read = rest[2].parse().ok()?;
        let sectors_written = rest[6].parse().ok()?;
        let io_ticks_ms = rest[9].parse().ok()?;
        return Some(DiskPrev {
            sectors_read,
            sectors_written,
            io_ticks_ms,
        });
    }
    None
}

fn find_amdgpu_dir() -> Option<PathBuf> {
    let entries = fs::read_dir("/sys/class/drm").ok()?;
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("card") && !name.contains('-') {
            let dev = entry.path().join("device");
            if dev.join("gpu_busy_percent").exists() && dev.join("mem_info_vram_used").exists() {
                candidates.push(dev);
            }
        }
    }
    candidates.sort();
    candidates.into_iter().next()
}

fn detect_system_disk() -> Option<String> {
    let content = fs::read_to_string("/proc/self/mountinfo").ok()?;
    // Try "/" first, then fall back to "/var", "/home", "/etc" (useful in sandboxes/containers).
    for target in ["/", "/var", "/home", "/etc"] {
        if let Some(dev_path) = find_mount_source(&content, target) {
            if let Some(disk) = resolve_parent_disk(&dev_path) {
                return Some(disk);
            }
        }
    }
    None
}

fn find_mount_source(mountinfo: &str, mount_point: &str) -> Option<String> {
    for line in mountinfo.lines() {
        let (left, right) = line.split_once(" - ")?;
        let left_fields: Vec<&str> = left.split_whitespace().collect();
        if left_fields.len() < 5 {
            continue;
        }
        if left_fields[4] == mount_point {
            let right_fields: Vec<&str> = right.split_whitespace().collect();
            if right_fields.len() >= 2 && right_fields[1].starts_with("/dev/") {
                return Some(right_fields[1].to_string());
            }
        }
    }
    None
}

fn resolve_parent_disk(dev_path: &str) -> Option<String> {
    let name = Path::new(dev_path).file_name()?.to_string_lossy().to_string();
    let block_path = Path::new("/sys/class/block").join(&name);
    if !block_path.exists() {
        return None;
    }
    // Partitions have a `partition` file; their real parent dir is the whole disk.
    if block_path.join("partition").exists() {
        if let Ok(canon) = fs::canonicalize(&block_path) {
            if let Some(parent) = canon.parent().and_then(|p| p.file_name()) {
                return Some(parent.to_string_lossy().to_string());
            }
        }
    }
    Some(name)
}
