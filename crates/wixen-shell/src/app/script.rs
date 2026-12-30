//! Test driver (`--script`): dispatchers, pauses, screenshots and simulated mouse drags.

use super::*;

pub(super) fn find_test_window(i: usize) -> Option<Win> {
    let title: Vec<u16> = format!("wixen test {i}\0").encode_utf16().collect();
    let class: Vec<u16> = format!("{TEST_CLASS}\0").encode_utf16().collect();
    unsafe {
        FindWindowW(
            windows::core::PCWSTR(class.as_ptr()),
            windows::core::PCWSTR(title.as_ptr()),
        )
    }
    .ok()
    .map(Win::from_hwnd)
}

/// Test driver: `dispatcher arg; sleep MS; snap FILE.bmp; quit`, plus mouse simulation.
pub(super) fn spawn_script(script: String, tx: Sender<Cmd>, wake: impl Fn() + Send + 'static, snap_area: Rect) {
    std::thread::spawn(move || {
        let send = |c: Cmd| {
            let _ = tx.send(c);
            wake();
        };
        std::thread::sleep(Duration::from_millis(800));
        // Running `flashwatch`es (joined by `flashwait` and before `quit`).
        let mut watches: Vec<std::thread::JoinHandle<()>> = Vec::new();
        for item in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (head, rest) = item.split_once(' ').unwrap_or((item, ""));
            let words: Vec<&str> = rest.split_whitespace().collect();
            let a: Vec<i32> = words.iter().filter_map(|s| s.parse().ok()).collect();
            match head {
                "sleep" => std::thread::sleep(Duration::from_millis(rest.trim().parse().unwrap_or(500))),
                "snap" => {
                    let r = capture::screenshot_bmp(snap_area, std::path::Path::new(rest.trim()))
                        .with_context(|| format!("snap {rest}"));
                    match r {
                        Ok(()) => info!("snapshot {}", rest.trim()),
                        Err(e) => warn!("{e:#}"),
                    }
                }
                // Title-bar button clicks as the input hook reports them.
                "closereq" | "minbtn" | "maxbtn" if a.len() == 1 => {
                    info!("script: {item}");
                    if let Some(w) = find_test_window(a[0] as usize) {
                        send(Cmd::Input(match head {
                            "minbtn" => InputEvent::MinimizeRequest(w.0),
                            "maxbtn" => InputEvent::MaximizeRequest(w.0),
                            _ => InputEvent::CloseRequest(w.0),
                        }));
                    }
                }
                // `restore N`: test window N, minimized, as its icon in the bar brings it back.
                "restore" if a.len() == 1 => {
                    info!("script: {item}");
                    send(Cmd::SimRestore(a[0] as usize));
                }
                "zorder" => {
                    let order: Vec<String> = win::enum_windows()
                        .into_iter()
                        .filter(|w| w.class() == TEST_CLASS && w.is_visible())
                        .map(|w| w.title().replace("wixen test ", "t"))
                        .collect();
                    info!("z-order (top first): {}", order.join(" > "));
                }
                "fg" => info!("foreground: {:?}", win::foreground().map(|w| (w.class(), w.title()))),
                // Window a click at (x, y) would reach.
                "hit" if a.len() == 2 => {
                    let p = windows::Win32::Foundation::POINT { x: a[0], y: a[1] };
                    let w = Win::from_hwnd(unsafe { WindowFromPoint(p) });
                    let top = Win::from_hwnd(unsafe { GetAncestor(w.hwnd(), GA_ROOT) });
                    info!("hit ({}, {}): {} '{}'", a[0], a[1], top.class(), top.title());
                }
                // Real frames of the test windows (what the screen shows outside the overlay).
                "rects" => {
                    let r: Vec<String> = (0..16)
                        .filter_map(|i| find_test_window(i).map(|w| (i, w.frame_rect())))
                        .map(|(i, f)| format!("t{i}=[{}..{} x {}]", f.x, f.right(), f.w))
                        .collect();
                    info!("rects {}: {}", rest.trim(), r.join(" "));
                }
                "activate" if a.len() == 1 => {
                    info!("script: {item}");
                    if let Some(w) = find_test_window(a[0] as usize) {
                        win::focus_window(w);
                    }
                }
                // monitors all / monitors 0,1 / monitors halves (each one now makes two, side by
                // side): simulate a monitor configuration.
                "monitors" => {
                    info!("script: {item}");
                    let keep = match rest.trim() {
                        "all" => None,
                        "halves" => Some(Vec::new()),
                        s => Some(s.split(',').filter_map(|i| i.trim().parse::<usize>().ok()).collect()),
                    };
                    send(Cmd::SimMonitors(keep));
                }
                "launcher" => {
                    info!("script: {item}");
                    testwin::launcher(rest.trim() != "hide");
                }
                "guide" => {
                    info!("script: {item}");
                    send(Cmd::SimGuide);
                }
                "spawnwin" => {
                    info!("script: {item}");
                    testwin::spawn_one();
                }
                // `flashwatch MS LABEL`: watch the test monitor for flashes while the next
                // commands run (see dev::flashwatch).
                "flashwatch" => {
                    info!("script: {item}");
                    let ms = words.first().and_then(|v| v.parse().ok()).unwrap_or(1000);
                    let label = words.get(1).unwrap_or(&"watch").to_string();
                    watches.push(std::thread::spawn(move || {
                        if let Err(e) = crate::dev::flashwatch::watch(snap_area, ms, &label) {
                            warn!("flashwatch {label}: {e:#}");
                        }
                    }));
                }
                "flashwait" => watches.drain(..).for_each(|t| {
                    let _ = t.join();
                }),
                "quit" => {
                    watches.drain(..).for_each(|t| {
                        let _ = t.join();
                    });
                    send(Cmd::Quit);
                    return;
                }
                // Win+wheel at (x, y): `wheel X Y down|up`.
                "wheel" if a.len() == 2 => {
                    info!("script: {item}");
                    let d = if words.get(2) == Some(&"up") { -1 } else { 1 };
                    send(Cmd::Input(InputEvent::Action(
                        Action::Workspace(WsTarget::Relative(d)),
                        Some((a[0], a[1])),
                    )));
                }
                // bindm simulation: `mousedown move|resize|workspace X Y`, `mousemove X Y`, `mouseup X Y`.
                "mousedown" if a.len() == 2 => {
                    info!("script: {item}");
                    let act = match words.first() {
                        Some(&"resize") => MouseAction::Resize,
                        Some(&"workspace") => MouseAction::MoveWorkspace,
                        _ => MouseAction::Move,
                    };
                    send(Cmd::Input(InputEvent::MouseDown(act, a[0], a[1])));
                }
                "mousemove" if a.len() == 2 => send(Cmd::Input(InputEvent::MouseMove(a[0], a[1]))),
                // bindc simulation: `click X Y dispatcher [arg]`.
                "click" if words.len() >= 3 => {
                    info!("script: {item}");
                    let (x, y) = (words[0].parse().unwrap_or(0), words[1].parse().unwrap_or(0));
                    match wixen_core::actions::parse(words[2], &words[3..].join(" ")) {
                        Ok(act) => send(Cmd::Input(InputEvent::Click(act, x, y))),
                        Err(e) => warn!("script: bad '{item}': {e}"),
                    }
                }
                "hover" if a.len() == 2 => {
                    info!("script: {item}");
                    send(Cmd::Input(InputEvent::Hover(a[0], a[1])));
                }
                "mouseup" if a.len() == 2 => {
                    info!("script: {item}");
                    send(Cmd::Input(InputEvent::MouseUp(a[0], a[1])));
                }
                // Title-bar drag simulation. `movewin`/`close` act on the window directly from this
                // thread, so the WM only learns about them through real WinEvents.
                "dragstart" | "dragend" | "movewin" | "shiftwin" | "growwin" | "close" => {
                    let Some(&i) = a.first() else {
                        warn!("script: bad '{item}'");
                        continue;
                    };
                    info!("script: {item}");
                    let tw = || find_test_window(i as usize);
                    match (head, a.len()) {
                        ("dragstart", _) => send(Cmd::SimDragStart(i as usize)),
                        ("dragend", _) => send(Cmd::SimDragEnd(i as usize)),
                        ("movewin", 5) => {
                            if let Some(w) = tw() {
                                let to = w.window_rect_for(Rect::new(a[1], a[2], a[3], a[4]));
                                win::set_window_rects(&[(w, to)], false);
                            }
                        }
                        ("shiftwin", 3) => {
                            if let Some(w) = tw() {
                                let r = w.window_rect();
                                win::set_window_rects(&[(w, r.translate(a[1], a[2]))], false);
                            }
                        }
                        ("growwin", 3) => {
                            if let Some(w) = tw() {
                                let f = w.frame_rect();
                                let to = w.window_rect_for(Rect::new(f.x, f.y, f.w + a[1], f.h + a[2]));
                                win::set_window_rects(&[(w, to)], false);
                            }
                        }
                        ("close", _) => {
                            if let Some(w) = tw() {
                                win::close_window(w);
                            }
                        }
                        _ => warn!("script: bad '{item}'"),
                    }
                }
                _ => match actions::parse(head, rest) {
                    Ok(a) => {
                        info!("script: {item}");
                        send(Cmd::Action(a));
                    }
                    Err(e) => warn!("script: {e}"),
                },
            }
        }
    });
}
