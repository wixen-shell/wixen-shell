//! Where each window was (monitor, workspace) when Wixen-Shell stopped: on the next start, the
//! windows still open go back there instead of all landing on the first workspaces.
//!
//! Saved on exit and every few seconds (in case Wixen-Shell is killed), in
//! `%APPDATA%\Wixen-Shell\session.json`. A window is recognised by its handle and process.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{json, Value};
use wixen_core::wm::Wm;

use crate::sys::win::Win;

/// One window: its monitor (stable key), workspace number on that monitor (1-based) and its
/// rank there (tiling order).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub pid: u32,
    pub monitor: String,
    pub ws: i32,
    pub order: usize,
}

#[derive(Default, Debug)]
pub struct Session {
    /// By window handle.
    pub windows: HashMap<u64, Entry>,
    /// Workspace number shown on each monitor (by key).
    pub active: Vec<(String, i32)>,
}

fn path() -> PathBuf {
    crate::conf::default_path().with_file_name("session.json")
}

/// The current placement of every managed window.
pub fn capture(wm: &Wm) -> Value {
    let mut windows = Vec::new();
    let mut active = Vec::new();
    for m in &wm.monitors {
        if let Some(i) = m.channel.iter().position(|w| *w == m.active_ws) {
            active.push(json!({ "monitor": m.key, "ws": i + 1 }));
        }
        for (i, ws_id) in m.channel.iter().enumerate() {
            let Some(ws) = wm.workspaces.get(ws_id) else { continue };
            // Tiling order first, then the floating and minimized ones.
            let mut ids = ws.tree.windows();
            ids.extend(ws.floating.iter().copied());
            let mut rest: Vec<u64> = wm
                .windows
                .iter()
                .filter(|(id, s)| s.ws == *ws_id && !ids.contains(id))
                .map(|(id, _)| *id)
                .collect();
            rest.sort();
            ids.extend(rest);
            for (order, id) in ids.into_iter().enumerate() {
                windows.push(json!({
                    "hwnd": id,
                    "pid": Win::from_id(id).pid(),
                    "monitor": m.key,
                    "ws": i + 1,
                    "order": order,
                }));
            }
        }
    }
    json!({ "windows": windows, "active": active })
}

pub fn save(wm: &Wm) {
    let text = capture(wm).to_string();
    // Written next to it, then renamed: never a half-written file.
    let tmp = path().with_extension("json.tmp");
    if std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, path()))
        .is_err()
    {
        tracing::debug!("session: cannot save {}", path().display());
    }
}

pub fn parse(v: &Value) -> Session {
    let mut s = Session::default();
    for w in v["windows"].as_array().into_iter().flatten() {
        let (Some(hwnd), Some(pid), Some(monitor), Some(ws), Some(order)) = (
            w["hwnd"].as_u64(),
            w["pid"].as_u64(),
            w["monitor"].as_str(),
            w["ws"].as_i64(),
            w["order"].as_u64(),
        ) else {
            continue;
        };
        s.windows.insert(
            hwnd,
            Entry {
                pid: pid as u32,
                monitor: monitor.to_string(),
                ws: ws as i32,
                order: order as usize,
            },
        );
    }
    for a in v["active"].as_array().into_iter().flatten() {
        if let (Some(m), Some(ws)) = (a["monitor"].as_str(), a["ws"].as_i64()) {
            s.active.push((m.to_string(), ws as i32));
        }
    }
    s
}

pub fn load() -> Session {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| parse(&v))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wixen_core::geom::Rect;
    use wixen_core::layout::Gaps;
    use wixen_core::wm::AddPlace;

    #[test]
    fn placement_survives_a_save_and_load() {
        let mons = vec![
            (
                "left".to_string(),
                Rect::new(0, 0, 1920, 1080),
                Rect::new(0, 0, 1920, 1080),
            ),
            (
                "right".to_string(),
                Rect::new(1920, 0, 1920, 1080),
                Rect::new(1920, 0, 1920, 1080),
            ),
        ];
        let mut wm = Wm::new_keyed(&mons, Gaps::default());
        // 1, 2 on left #1; 3 on left #2; 4 on right #1; left shows #2.
        wm.add_window(
            1,
            false,
            Rect::new(10, 10, 100, 100),
            AddPlace::Channel {
                monitor: 0,
                index: Some(1),
            },
        );
        wm.add_window(
            2,
            false,
            Rect::new(10, 10, 100, 100),
            AddPlace::Channel {
                monitor: 0,
                index: Some(1),
            },
        );
        wm.add_window(
            3,
            false,
            Rect::new(10, 10, 100, 100),
            AddPlace::Channel {
                monitor: 0,
                index: Some(2),
            },
        );
        wm.add_window(
            4,
            false,
            Rect::new(2000, 10, 100, 100),
            AddPlace::Channel {
                monitor: 1,
                index: Some(1),
            },
        );
        wm.monitors[0].active_ws = wm.monitors[0].channel[1];
        let s = parse(&capture(&wm));
        let at = |w: u64| s.windows.get(&w).map(|e| (e.monitor.as_str(), e.ws, e.order));
        assert_eq!(at(1), Some(("left", 1, 0)));
        assert_eq!(at(2), Some(("left", 1, 1)));
        assert_eq!(at(3), Some(("left", 2, 0)));
        assert_eq!(at(4), Some(("right", 1, 0)));
        assert!(s.active.contains(&("left".to_string(), 2)));
        assert!(s.active.contains(&("right".to_string(), 1)));
    }
}
