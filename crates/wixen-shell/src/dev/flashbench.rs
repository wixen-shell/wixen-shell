//! `wixen-shell flashbench [--quick] [--no-veil]`: the flash regression suite. Each scenario is
//! a fresh test run (`--test`, rightmost monitor) watched by `flashwatch`; the opening ones,
//! with test windows mimicking real applications, must never flash. The others are reported
//! (flashes known, not fixed yet).

use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

#[derive(Clone, Copy)]
struct Scenario {
    name: &'static str,
    /// Environment of the test run (test window behaviors).
    env: &'static [&'static str],
    heavy: bool,
    windows: usize,
    /// Script between the start of the watch and its end.
    script: &'static str,
    /// An opening: must never flash.
    must_pass: bool,
}

const OPENINGS: [Scenario; 5] = [
    opening("open-plain", &["WIXEN_TEST_PLAIN"]),
    opening("open-cloaked", &["WIXEN_TEST_CLOAK"]),
    opening("open-untitled", &["WIXEN_TEST_CLOAK", "WIXEN_TEST_UNTITLED"]),
    opening("open-frameless", &["WIXEN_TEST_FRAMELESS"]),
    opening("open-early-focus", &["WIXEN_TEST_PLAIN", "WIXEN_TEST_EARLYFOCUS"]),
];

const fn opening(name: &'static str, env: &'static [&'static str]) -> Scenario {
    Scenario {
        name,
        env,
        heavy: false,
        windows: 2,
        script: "spawnwin",
        must_pass: true,
    }
}

/// (Run with and without slow repaints.)
const fn other(name: &'static str, script: &'static str) -> Scenario {
    Scenario {
        name,
        env: &["WIXEN_TEST_CLOAK"],
        heavy: false,
        windows: 3,
        script,
        must_pass: false,
    }
}

const OTHERS: [Scenario; 9] = [
    other("close", "activate 1; sleep 300; killactive"),
    other("swap", "swapwindow l"),
    other("resize", "activate 1; sleep 300; resizeactive 200 0"),
    other(
        "float",
        "activate 1; sleep 300; togglefloating; sleep 700; togglefloating",
    ),
    other("workspace", "workspace +1; sleep 700; workspace -1"),
    other(
        "movetows",
        "activate 1; sleep 300; movetoworkspace +1; sleep 700; workspace -1",
    ),
    other("fullscreen", "activate 1; sleep 300; fullscreen; sleep 700; fullscreen"),
    other("minimize", "activate 1; sleep 300; minimize; sleep 700; activate 1"),
    // Each change starts before the animation of the previous one is over.
    other(
        "relaunch",
        "spawnwin; sleep 250; spawnwin; sleep 250; killactive; sleep 100; spawnwin",
    ),
];

/// Runs of each opening scenario (one noisy run is tolerated: the watch sees the whole monitor,
/// the user's own windows behind the test ones included).
const OPENING_RUNS: usize = 3;

fn log_path() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("wixen-shell-test.log")
}

/// One test run: the number of flashes found and their descriptions (None: no result).
fn run(sc: &Scenario, label: &str, no_veil: bool) -> Result<Option<(usize, Vec<String>)>> {
    let exe = std::env::current_exe()?;
    let script = format!(
        "sleep 500; flashwatch 1800 {label}; sleep 300; {}; flashwait; quit",
        sc.script
    );
    let mut cmd = Command::new(exe);
    cmd.arg("--test").arg(sc.windows.to_string());
    if sc.heavy {
        cmd.arg("--heavy");
    }
    cmd.arg("--script").arg(script);
    for var in sc.env {
        cmd.env(var, "1");
    }
    if no_veil {
        cmd.env("WIXEN_NO_VEIL", "1");
    }
    let mut child = cmd
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("test run")?;
    let end = Instant::now() + Duration::from_secs(60);
    while child.try_wait()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            anyhow::bail!("{label}: the test run did not end");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let log = std::fs::read_to_string(log_path()).unwrap_or_default();
    let head = format!("flashwatch {label}: ");
    let mut count = None;
    let mut details = Vec::new();
    for line in log.lines() {
        let Some(rest) = line.split_once(&head).map(|(_, r)| r) else {
            continue;
        };
        if rest.starts_with('+') {
            details.push(rest.to_string());
        } else if let Some(pos) = rest.find(" flash(es)") {
            // `... longest gap 300 ms), 2 flash(es) on ...`
            count = rest[..pos].rsplit(' ').next().and_then(|n| n.parse::<usize>().ok());
        }
    }
    Ok(count.map(|n| (n, details)))
}

pub fn cli(args: &[String]) -> Result<()> {
    let quick = args.iter().any(|a| a == "--quick");
    let no_veil = args.iter().any(|a| a == "--no-veil");
    println!(
        "flashbench{}{}: test windows on the rightmost monitor\n",
        if quick { " --quick" } else { "" },
        if no_veil { " --no-veil" } else { "" }
    );
    let mut failed = Vec::new();
    for sc in &OPENINGS {
        let mut bad = 0;
        let mut notes = Vec::new();
        for i in 1..=OPENING_RUNS {
            match run(sc, &format!("{}-{i}", sc.name), no_veil)? {
                Some((0, _)) => {}
                Some((_, d)) => {
                    bad += 1;
                    notes.extend(d);
                }
                None => {
                    bad += 1;
                    notes.push("no result".into());
                }
            }
        }
        let verdict = match bad {
            0 => "ok",
            1 => "ok (1 noisy run)",
            _ => "FAIL",
        };
        println!("{:<16} {bad}/{OPENING_RUNS} runs with a flash  {verdict}", sc.name);
        for n in &notes {
            println!("    {n}");
        }
        if bad > 1 && sc.must_pass {
            failed.push(sc.name);
        }
    }
    if !quick {
        println!("\nknown, reported only:");
        for sc in &OTHERS {
            for heavy in [false, true] {
                let sc = Scenario { heavy, ..*sc };
                let label = format!("{}{}", sc.name, if heavy { "-heavy" } else { "" });
                match run(&sc, &label, no_veil)? {
                    Some((n, d)) => {
                        println!("{label:<16} {n} flash(es)");
                        for n in d {
                            println!("    {n}");
                        }
                    }
                    None => println!("{label:<16} no result"),
                }
            }
        }
    }
    if failed.is_empty() {
        println!("\nPASS");
        Ok(())
    } else {
        anyhow::bail!("FAIL: {}", failed.join(", "))
    }
}
