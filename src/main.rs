mod collectors;
mod font;
mod format;
mod ipc;
mod render;
mod wayland;

use std::time::{Duration, Instant};

use collectors::Sensors;
use format::{format_metrics, lines_to_plain};
use ipc::{Command, IpcServer};
use render::render_lines;
use wayland::OverlayClient;

struct Config {
    interval_ms: u64,
    margin: i32,
    scale: usize,
    use_color: bool,
    start_hidden: bool,
    disk_override: Option<String>,
    print_only: bool,
    subcommand: Option<Command>,
}

fn parse_args() -> Result<Config, String> {
    let mut cfg = Config {
        interval_ms: 1000,
        margin: 0,
        scale: 1,
        use_color: true,
        start_hidden: false,
        disk_override: None,
        print_only: false,
        subcommand: None,
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "daemon" => {}
            "toggle" => cfg.subcommand = Some(Command::Toggle),
            "show" => cfg.subcommand = Some(Command::Show),
            "hide" => cfg.subcommand = Some(Command::Hide),
            "quit" => cfg.subcommand = Some(Command::Quit),
            "--interval-ms" => {
                let v = args.next().ok_or("missing value for --interval-ms")?;
                cfg.interval_ms = v.parse::<u64>().map_err(|_| "invalid --interval-ms")?.max(100);
            }
            "--margin" => {
                let v = args.next().ok_or("missing value for --margin")?;
                cfg.margin = v.parse::<i32>().map_err(|_| "invalid --margin")?.max(0);
            }
            "--scale" => {
                let v = args.next().ok_or("missing value for --scale")?;
                cfg.scale = v.parse::<usize>().map_err(|_| "invalid --scale")?.clamp(1, 4);
            }
            "--disk" => {
                cfg.disk_override = Some(args.next().ok_or("missing value for --disk")?);
            }
            "--no-color" => cfg.use_color = false,
            "--hidden" => cfg.start_hidden = true,
            "--print" => cfg.print_only = true,
            "-h" | "--help" => {
                println!(
                    "sysoverlay [daemon|toggle|show|hide|quit] [options]\n\
                     \n\
                     Options:\n\
                       --interval-ms <ms>   Refresh interval (default: 1000)\n\
                       --margin <px>        Top/right margin in px (default: 0)\n\
                       --scale <1..4>       Integer font scale (default: 1)\n\
                       --disk <dev>         Override system SSD device (e.g. sdb)\n\
                       --no-color           Disable colorblind-accessible threshold colors\n\
                       --hidden             Start hidden\n\
                       --print              Print one metric snapshot and exit"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(cfg)
}

fn main() {
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sysoverlay: {e}");
            std::process::exit(2);
        }
    };

    if let Some(cmd) = cfg.subcommand {
        if let Err(e) = ipc::send_command(cmd) {
            eprintln!("sysoverlay: {e}");
            std::process::exit(1);
        }
        return;
    }

    let mut sensors = Sensors::new(cfg.disk_override.as_deref());

    if cfg.print_only {
        let _ = sensors.sample();
        std::thread::sleep(Duration::from_millis(250));
        let metrics = sensors.sample();
        let lines = format_metrics(&metrics, cfg.use_color);
        if let Some(disk) = sensors.disk_name() {
            eprintln!("disk={disk}");
        }
        println!("{}", lines_to_plain(&lines));
        return;
    }

    let ipc = match IpcServer::bind() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sysoverlay: {e}");
            std::process::exit(1);
        }
    };
    ipc::install_sigusr1();

    let mut wl = match OverlayClient::connect(cfg.margin) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sysoverlay: {e}");
            std::process::exit(1);
        }
    };

    let interval = Duration::from_millis(cfg.interval_ms);
    let mut visible = !cfg.start_hidden;
    let mut last_lines = Vec::new();
    let mut next_tick = Instant::now();

    if visible {
        let lines = format_metrics(&sensors.sample(), cfg.use_color);
        let frame = render_lines(&lines, cfg.scale);
        if let Err(e) = wl.show(&frame) {
            eprintln!("sysoverlay: {e}");
            std::process::exit(1);
        }
        last_lines = lines;
        next_tick = Instant::now() + interval;
    }

    loop {
        if ipc::take_sigusr1() {
            visible = !visible;
            if visible {
                let lines = format_metrics(&sensors.sample(), cfg.use_color);
                let frame = render_lines(&lines, cfg.scale);
                let _ = wl.show(&frame);
                last_lines = lines;
                next_tick = Instant::now() + interval;
            } else {
                wl.hide();
            }
        }

        let timeout_ms: i32 = if visible {
            let now = Instant::now();
            if now >= next_tick {
                0
            } else {
                next_tick.duration_since(now).as_millis().min(i32::MAX as u128) as i32
            }
        } else {
            -1 // Sleep indefinitely when hidden (0% CPU).
        };

        let mut fds = [
            libc::pollfd {
                fd: wl.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: ipc.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];

        unsafe {
            libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms);
        }

        if fds[0].revents & libc::POLLIN != 0 {
            if let Err(e) = wl.dispatch_pending() {
                eprintln!("sysoverlay: {e}");
                break;
            }
        }

        if fds[1].revents & libc::POLLIN != 0 {
            while let Some(cmd) = ipc.poll_command() {
                match cmd {
                    Command::Quit => return,
                    Command::Toggle => visible = !visible,
                    Command::Show => visible = true,
                    Command::Hide => visible = false,
                }
                if visible {
                    let lines = format_metrics(&sensors.sample(), cfg.use_color);
                    let frame = render_lines(&lines, cfg.scale);
                    let _ = wl.show(&frame);
                    last_lines = lines;
                    next_tick = Instant::now() + interval;
                } else {
                    wl.hide();
                }
            }
        }

        if visible && Instant::now() >= next_tick {
            let lines = format_metrics(&sensors.sample(), cfg.use_color);
            if lines != last_lines {
                let frame = render_lines(&lines, cfg.scale);
                if let Err(e) = wl.present(&frame) {
                    eprintln!("sysoverlay: {e}");
                    break;
                }
                last_lines = lines;
            }
            next_tick = Instant::now() + interval;
        }
    }
}
