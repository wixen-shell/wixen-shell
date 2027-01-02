//! The window manager's state when Wixen-Shell stopped (or went to classic Windows mode): on the
//! next start, the windows still open, minimized ones included, go back where they were and as
//! they were, instead of all landing on the first workspaces.
//!
//! Each window: its monitor, workspace and rank there, tiled or floating (waiting for room or
//! not), pinned, enlarged by `focus` or not, its floating frame and the invisible borders it had
//! shown. Each workspace: the shape of its tiling (with the place kept for its minimized windows),
//! its fullscreen window and its mode.
//! Each monitor: the workspace it shows. Each snapshot (`savesnapshot`): the workspaces it shows.
//!
//! Saved on exit and every few seconds (in case Wixen-Shell is killed), in
//! `%APPDATA%\Wixen-Shell\session.json`. A window is recognised by its handle and process.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};
use wixen_core::geom::{Insets, Rect};
use wixen_core::layout::Shape;
use wixen_core::wm::Wm;

use crate::sys::win::Win;

/// One window: its monitor (stable key), workspace number on that monitor (1-based) and its
/// rank there (tiling order), then how it was (absent from an older session: as rules decide).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub pid: u32,
    pub monitor: String,
    pub ws: i32,
    pub order: usize,
    pub floating: Option<bool>,
    pub pinned: bool,
    pub pin_floated: bool,
    pub waiting: bool,
    /// Floating because its workspace was in `floating` mode.
    pub freed: bool,
    pub zoomed: bool,
    /// Floating frame, relative to its monitor's work area.
    pub rect: Option<Rect>,
    pub borders: Option<Insets>,
}

/// One workspace, by its monitor (key) and number there.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedWs {
    pub monitor: String,
    pub ws: i32,
    pub tree: Option<Shape>,
    /// `master` mode: the share of its large window.
    pub master: Option<f64>,
    /// `scrolling` mode: the widths of its columns, those resized.
    pub ribbon: Option<HashMap<u64, f64>>,
    /// `floating` mode.
    pub free: bool,
    pub fullscreen: Option<u64>,
    /// `focus` mode: the tiles it keeps minimized and the tiling to come back to.
    pub focus: Option<(Vec<u64>, Option<Shape>)>,
}

#[derive(Default, Debug)]
pub struct Session {
    /// By window handle.
    pub windows: HashMap<u64, Entry>,
    pub workspaces: Vec<SavedWs>,
    /// Workspace number shown on each monitor (by key).
    pub active: Vec<(String, i32)>,
    /// Snapshot number, then the workspaces it shows (monitor key and number), the focused
    /// monitor's first.
    pub snapshots: Vec<(u8, Vec<(String, i32)>)>,
}

fn path() -> PathBuf {
    crate::conf::default_path().with_file_name("session.json")
}

fn shape_json(s: &Shape) -> Value {
    match s {
        Shape::Leaf(w) => json!(w),
        Shape::Split {
            a,
            b,
            horizontal,
            ratio,
            auto,
        } => json!({ "a": shape_json(a), "b": shape_json(b), "h": horizontal, "r": ratio, "auto": auto }),
    }
}

fn shape_of(v: &Value) -> Option<Shape> {
    if let Some(w) = v.as_u64() {
        return Some(Shape::Leaf(w));
    }
    // (Null indexes to null: without this, a missing tree would recurse forever.)
    if !v.is_object() {
        return None;
    }
    Some(Shape::Split {
        a: Box::new(shape_of(&v["a"])?),
        b: Box::new(shape_of(&v["b"])?),
        horizontal: v["h"].as_bool()?,
        ratio: v["r"].as_f64()?,
        auto: v["auto"].as_bool()?,
    })
}

fn ints<const N: usize>(v: &Value) -> Option<[i32; N]> {
    let a = v.as_array().filter(|a| a.len() == N)?;
    let mut out = [0; N];
    for (o, x) in out.iter_mut().zip(a) {
        *o = i32::try_from(x.as_i64()?).ok()?;
    }
    Some(out)
}

/// The current state of every managed window and workspace.
pub fn capture(wm: &Wm) -> Value {
    let mut windows = Vec::new();
    let mut workspaces = Vec::new();
    let mut active = Vec::new();
    for m in &wm.monitors {
        if let Some(i) = m.channel.iter().position(|w| *w == m.active_ws) {
            active.push(json!({ "monitor": m.key, "ws": i + 1 }));
        }
        for (i, ws_id) in m.channel.iter().enumerate() {
            let Some(ws) = wm.workspaces.get(ws_id) else { continue };
            workspaces.push(json!({
                "monitor": m.key,
                "ws": i + 1,
                "tree": ws.tree.shape().as_ref().map(shape_json),
                "master": ws.tree.master,
                "ribbon": ws.tree.ribbon.as_ref().map(|r| r.widths.iter().collect::<Vec<_>>()),
                "free": ws.free,
                "fullscreen": ws.fullscreen,
                "focus": ws.focus.as_ref().map(|f| json!({
                    "minimized": f.minimized,
                    "saved": f.saved.shape().as_ref().map(shape_json),
                })),
            }));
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
                let Some(s) = wm.windows.get(&id) else { continue };
                let w = Win::from_id(id);
                let r = s.float_rect.translate(-m.work.x, -m.work.y);
                windows.push(json!({
                    "hwnd": id,
                    "pid": w.pid(),
                    "monitor": m.key,
                    "ws": i + 1,
                    "order": order,
                    "floating": s.floating,
                    "pinned": s.pinned,
                    "pin_floated": s.pin_floated,
                    "waiting": s.waiting,
                    "freed": s.freed,
                    "zoomed": s.zoomed,
                    "minimized": s.minimized,
                    "rect": [r.x, r.y, r.w, r.h],
                    "borders": w.known_borders().map(|b| [b.l, b.t, b.r, b.b]),
                }));
            }
        }
    }
    let place = |ws: &i32| {
        let m = &wm.monitors[wm.workspaces.get(ws)?.monitor];
        Some(json!({ "monitor": m.key, "ws": m.channel.iter().position(|x| x == ws)? + 1 }))
    };
    let snapshots: Vec<Value> = wm
        .snapshots
        .iter()
        .map(|(n, shown)| json!({ "n": n, "shown": shown.iter().filter_map(place).collect::<Vec<_>>() }))
        .collect();
    json!({ "windows": windows, "workspaces": workspaces, "active": active, "snapshots": snapshots })
}

pub fn save(wm: &Wm) {
    /// What the file holds: not written again every few seconds while nothing changes.
    static SAVED: Mutex<String> = Mutex::new(String::new());
    let Ok(mut saved) = SAVED.lock() else { return };
    let text = capture(wm).to_string();
    if *saved == text {
        return;
    }
    if crate::conf::write_atomic(&path(), &text).is_err() {
        tracing::debug!("session: cannot save {}", path().display());
        return;
    }
    *saved = text;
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
                floating: w["floating"].as_bool(),
                pinned: w["pinned"].as_bool().unwrap_or(false),
                pin_floated: w["pin_floated"].as_bool().unwrap_or(false),
                waiting: w["waiting"].as_bool().unwrap_or(false),
                freed: w["freed"].as_bool().unwrap_or(false),
                zoomed: w["zoomed"].as_bool().unwrap_or(false),
                rect: ints::<4>(&w["rect"])
                    .map(|[x, y, w, h]| Rect::new(x, y, w, h))
                    .filter(|r| r.w > 0 && r.h > 0),
                borders: ints::<4>(&w["borders"]).map(|[l, t, r, b]| Insets { l, t, r, b }),
            },
        );
    }
    for x in v["workspaces"].as_array().into_iter().flatten() {
        let (Some(monitor), Some(ws)) = (x["monitor"].as_str(), x["ws"].as_i64()) else {
            continue;
        };
        let ids = |v: &Value| {
            v.as_array()
                .map(|a| a.iter().filter_map(Value::as_u64).collect::<Vec<_>>())
        };
        s.workspaces.push(SavedWs {
            monitor: monitor.to_string(),
            ws: ws as i32,
            tree: shape_of(&x["tree"]),
            master: x["master"].as_f64(),
            ribbon: x["ribbon"].as_array().map(|a| {
                a.iter()
                    .filter_map(|c| Some((c[0].as_u64()?, c[1].as_f64()?)))
                    .collect()
            }),
            free: x["free"].as_bool().unwrap_or(false),
            fullscreen: x["fullscreen"].as_u64(),
            focus: ids(&x["focus"]["minimized"]).map(|m| (m, shape_of(&x["focus"]["saved"]))),
        });
    }
    s.active = places(&v["active"]);
    for x in v["snapshots"].as_array().into_iter().flatten() {
        if let Some(n) = x["n"].as_u64().and_then(|n| u8::try_from(n).ok()) {
            s.snapshots.push((n, places(&x["shown"])));
        }
    }
    s
}

/// A list of workspaces, each by its monitor (key) and number there.
fn places(v: &Value) -> Vec<(String, i32)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["monitor"].as_str()?.to_string(), a["ws"].as_i64()? as i32)))
        .collect()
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
    use wixen_core::wm::{AddPlace, MonitorArea};

    #[test]
    fn placement_survives_a_save_and_load() {
        let (left, right) = (Rect::new(0, 0, 1920, 1080), Rect::new(1920, 0, 1920, 1080));
        let mons = vec![
            MonitorArea::new("left", left, left),
            MonitorArea::new("right", right, right),
        ];
        let mut wm = Wm::new(&mons, Gaps::default());
        // 1, 2 on left #1; 3 on left #2; 4 on right #1 (floating, pinned); left shows #2.
        let on = |monitor, index| AddPlace::Channel {
            monitor,
            index: Some(index),
        };
        wm.add_window(1, false, Rect::new(10, 10, 100, 100), on(0, 1));
        wm.add_window(2, false, Rect::new(10, 10, 100, 100), on(0, 1));
        wm.add_window(3, false, Rect::new(10, 10, 100, 100), on(0, 2));
        wm.add_window(4, true, Rect::new(2000, 10, 300, 200), on(1, 1));
        wm.toggle_pin(4);
        wm.windows.get_mut(&4).unwrap().waiting = true;
        wm.windows.get_mut(&4).unwrap().zoomed = true;
        wm.monitors[0].active_ws = wm.monitors[0].channel[1];
        wm.workspaces.get_mut(&wm.monitors[0].channel[0]).unwrap().fullscreen = Some(2);
        wm.workspaces.get_mut(&wm.monitors[0].channel[0]).unwrap().tree.master = Some(0.7);
        wm.set_mode(wm.monitors[0].channel[1], wixen_core::layout::Mode::Floating);
        let right = wm.monitors[1].active_ws;
        wm.set_mode(right, wixen_core::layout::Mode::Scrolling);
        let ribbon = wm.workspaces.get_mut(&right).unwrap().tree.ribbon.as_mut();
        ribbon.unwrap().widths.insert(4, 0.6);
        wm.focused_monitor = 1;
        wm.dispatch(&wixen_core::actions::Action::SaveSnapshot(3));
        let s = parse(&capture(&wm));
        let shown = vec![("right".to_string(), 1), ("left".to_string(), 2)];
        assert_eq!(s.snapshots, vec![(3, shown)]);
        let at = |w: u64| s.windows.get(&w).map(|e| (e.monitor.as_str(), e.ws, e.order));
        assert_eq!(at(1), Some(("left", 1, 0)));
        assert_eq!(at(2), Some(("left", 1, 1)));
        assert_eq!(at(3), Some(("left", 2, 0)));
        assert_eq!(at(4), Some(("right", 1, 0)));
        let four = &s.windows[&4];
        assert_eq!((four.floating, four.pinned, four.waiting), (Some(true), true, true));
        assert!(!s.windows[&1].waiting);
        assert!(s.windows[&3].freed && !four.freed && !s.windows[&1].freed);
        assert!(four.zoomed && !s.windows[&1].zoomed);
        assert_eq!(four.rect, Some(Rect::new(80, 10, 300, 200)));
        assert_eq!(s.windows[&1].floating, Some(false));
        assert!(s.active.contains(&("left".to_string(), 2)));
        assert!(s.active.contains(&("right".to_string(), 1)));
        let left1 = s.workspaces.iter().find(|w| w.monitor == "left" && w.ws == 1).unwrap();
        assert_eq!(left1.tree, wm.workspaces[&wm.monitors[0].channel[0]].tree.shape());
        assert_eq!((left1.fullscreen, left1.master), (Some(2), Some(0.7)));
        let ribbons: Vec<_> = s.workspaces.iter().filter_map(|w| w.ribbon.clone()).collect();
        assert_eq!(ribbons, [HashMap::from([(4, 0.6)])]);
        let free = |w: &SavedWs| w.free;
        assert_eq!(s.workspaces.iter().map(free).collect::<Vec<_>>(), [false, true, false]);
    }
}
