//! Answers to wxm (`windows`, `monitors`, `dispatch`...).

use super::*;

impl App {
    pub(super) fn client_json(&self, id: u64) -> serde_json::Value {
        let w = Win::from_id(id);
        let Some(s) = self.wm.windows.get(&id) else {
            return serde_json::json!({});
        };
        let pos = self.wm.ws_position(s.ws);
        let r = self.wm.last_rect(id).unwrap_or_else(|| w.frame_rect());
        let class = w.exe_stem();
        let fullscreen = self.wm.workspaces.get(&s.ws).is_some_and(|x| x.fullscreen == Some(id));
        serde_json::json!({
            "hwnd": format!("0x{id:x}"),
            "class": class,
            "title": w.title(),
            "wclass": w.class(),
            "app_id": w.app_id(),
            "pid": w.pid(),
            "monitor": pos.map(|p| p.0),
            "workspace": { "id": s.ws, "index": pos.map(|p| p.1) },
            "floating": s.floating,
            "fullscreen": fullscreen,
            "minimized": s.minimized,
            "pinned": s.pinned,
            "hidden": !self.wm.is_ws_visible(s.ws),
            "at": [r.x, r.y],
            "size": [r.w, r.h],
            "focused": self.wm.focused == Some(id),
        })
    }

    pub(super) fn workspace_json(&self, ws: i32) -> serde_json::Value {
        let pos = self.wm.ws_position(ws);
        let windows = self.wm.windows.values().filter(|s| s.ws == ws).count();
        serde_json::json!({
            "id": ws,
            "index": pos.map(|p| p.1),
            "monitor": pos.map(|p| p.0),
            "monitor_name": pos.and_then(|p| self.mons.get(p.0)).map(|m| m.device.clone()),
            "windows": windows,
            "active": self.wm.is_ws_visible(ws),
        })
    }

    pub(super) fn monitor_json(&self, i: usize) -> serde_json::Value {
        let (Some(st), Some(m)) = (self.wm.monitors.get(i), self.mons.get(i)) else {
            return serde_json::json!({});
        };
        let pos = self.wm.ws_position(st.active_ws);
        serde_json::json!({
            "id": i,
            "name": m.device,
            "description": m.key,
            "x": m.rect.x, "y": m.rect.y, "width": m.rect.w, "height": m.rect.h,
            "work_area": [m.work.x, m.work.y, m.work.w, m.work.h],
            "refresh_rate": m.refresh_hz,
            "scale": m.dpi as f64 / 96.0,
            "primary": m.primary,
            "focused": self.wm.focused_monitor == i,
            "active_workspace": { "id": st.active_ws, "index": pos.map(|p| p.1) },
            "workspaces": st.channel.len(),
        })
    }

    /// Answer a wxm request: `[j/]command args` (j/ = JSON output).
    pub(super) fn ipc_answer(&mut self, text: &str) -> String {
        let (json, rest) = match text.strip_prefix("j/") {
            Some(r) => (true, r),
            None => (false, text.trim_start_matches('/')),
        };
        let (cmd, args) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        debug!("wxm: {text}");
        let value = match cmd {
            "dispatch" => {
                let (d, a) = args.split_once(' ').unwrap_or((args, ""));
                return match actions::parse(d, a) {
                    Ok(act) => {
                        self.dispatch(act, None);
                        "ok".into()
                    }
                    Err(e) => format!("error: {e}"),
                };
            }
            "reload" => {
                self.load_config(false);
                return "ok".into();
            }
            "version" => serde_json::json!({ "name": "wixen-shell", "version": env!("CARGO_PKG_VERSION") }),
            "windows" => {
                let mut ids: Vec<u64> = self.wm.windows.keys().copied().collect();
                ids.sort();
                serde_json::Value::Array(ids.into_iter().map(|id| self.client_json(id)).collect())
            }
            "activewindow" => self
                .wm
                .focused
                .map(|f| self.client_json(f))
                .unwrap_or_else(|| serde_json::json!({})),
            "workspaces" => serde_json::Value::Array(
                self.wm
                    .monitors
                    .iter()
                    .flat_map(|m| m.channel.clone())
                    .map(|ws| self.workspace_json(ws))
                    .collect(),
            ),
            "activeworkspace" => self.workspace_json(self.wm.current_ws()),
            "monitors" => serde_json::Value::Array((0..self.wm.monitors.len()).map(|i| self.monitor_json(i)).collect()),
            _ => {
                return format!(
                    "error: unknown request '{cmd}' (dispatch, reload, windows, activewindow, workspaces, \
                     activeworkspace, monitors, version)"
                )
            }
        };
        if json {
            serde_json::to_string_pretty(&value).unwrap_or_default()
        } else {
            text_format(&value)
        }
    }

    // ── Launcher ─────────────────────────────────────────────────────────────────────────────
}

/// Human-readable wxm output: one `key: value` block per object.
pub(super) fn text_format(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Array(items) => items.iter().map(text_format).collect::<Vec<_>>().join("\n\n"),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| match v {
                Value::String(s) => format!("{k}: {s}"),
                Value::Null => format!("{k}: -"),
                Value::Object(o) if o.contains_key("id") => {
                    let index = o
                        .get("index")
                        .filter(|i| !i.is_null())
                        .map_or("-".into(), |i| i.to_string());
                    format!("{k}: {} (index {index})", o["id"])
                }
                other => format!("{k}: {other}"),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}
