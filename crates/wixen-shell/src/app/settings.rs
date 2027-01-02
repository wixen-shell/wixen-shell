//! Loading the configuration and applying it, the Windows settings Wixen-Shell changes, and the classic Windows mode.

use super::ui::exec;
use super::*;
use crate::sys::effects;
use crate::ui::recolor;

/// What the configuration says of the tiling.
fn set_wm_options(wm: &mut Wm, cfg: &Config) {
    wm.gaps = cfg.gaps;
    wm.set_layout_options(cfg.preserve_split, cfg.split_width_multiplier);
    wm.default_mode = cfg.layout;
    wm.overflow = cfg.overflow;
}

impl App {
    /// (Re)load the config file and apply it. `first`: startup (runs `exec-once`).
    pub(super) fn load_config(&mut self, first: bool) {
        let last = self.loaded.as_ref().map(|l| &l.parsed.config);
        let loaded = conf::load(self.config_path.as_deref(), last);
        let errors: Vec<String> = loaded.parsed.diags.iter().map(|d| d.to_string()).collect();
        for e in &errors {
            warn!("config: {e}");
        }
        let where_ = self
            .config_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "built-in".into());
        info!("config loaded from {where_}: {} error(s)", errors.len());
        let banner_area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
        // Windows' accent colour first: the colours below are read from it.
        if !self.only_test && !self.classic {
            if first {
                // Left changed by a Wixen-Shell that was killed.
                crate::sys::accent::recover();
            }
            crate::sys::accent::apply(&loaded.parsed.config);
        }
        // Colours follow Windows (accent colour, light / dark mode).
        let theme = crate::sys::theme::read();
        self.theme = theme;
        let mut cfg = loaded.parsed.config.clone();
        crate::sys::theme::apply(&mut cfg, &loaded.parsed.config, &theme);
        // The banner looks like the bar (font, colours).
        notify::set_style(&cfg.bar);
        i18n::set_language(cfg.language);
        crate::update::set_enabled(cfg.update_check);
        crate::sys::share::set_enabled(cfg.share);
        let t = tr();
        if !errors.is_empty() {
            let mut lines: Vec<String> = vec![(t.config_errors)(errors.len())];
            lines.extend(errors.iter().take(6).cloned());
            if errors.len() > 6 {
                lines.push((t.more_errors)(errors.len() - 6));
            }
            notify::show(&lines, notify::Kind::Error, banner_area, 12);
        } else if !first {
            notify::show(&[t.config_reloaded.to_string()], notify::Kind::Info, banner_area, 3);
        }

        if let Some(ms) = self.duration_override {
            for a in [
                &mut cfg.move_anim,
                &mut cfg.open_anim,
                &mut cfg.close_anim,
                &mut cfg.minimize_anim,
                &mut cfg.restore_anim,
                &mut cfg.cycle_anim,
                &mut cfg.ws_anim,
            ] {
                a.duration_ms = ms;
            }
        }
        set_wm_options(&mut self.wm, &cfg);
        self.anim.spec = cfg.move_anim;
        self.anim.zoom = cfg.resized_zoom;
        self.anim.frozen_for = Duration::from_millis(cfg.resized_hold);
        if self.keys {
            input::set_binds(
                cfg.binds.clone(),
                cfg.mouse_binds.clone(),
                cfg.click_binds.clone(),
                cfg.drag_threshold,
                cfg.scroll_event_delay,
            );
        }
        if first {
            // (Its own file in test runs.)
            recovery::recover_shell_cloaks();
        }
        if first && !self.only_test {
            // Settings left changed by a Wixen-Shell that was killed.
            effects::recover();
            taskbar::recover();
            crate::sys::cursors::recover();
        }
        // (Classic Windows mode: Windows keeps its own settings until Wixen-Shell takes over again.)
        if !self.classic {
            self.apply_system(&cfg, first);
        }
        if first {
            cfg.exec_once.iter().for_each(|c| exec(c));
        }
        cfg.exec.iter().for_each(|c| exec(c));
        let added_rules = if first {
            Vec::new()
        } else {
            cfg.rules_added_since(&self.cfg)
        };
        self.cfg = cfg;
        crate::ui::peek::set_dim(self.floating_look());
        self.loaded = Some(loaded);
        if self.classic {
            return;
        }
        let bands = self.bands();
        if self.bars_allowed && self.bars.configure(&self.cfg.bar, &self.mons) {
            // The bars reserve screen space: work areas changed.
            if first {
                self.apply_monitors(self.monitors_now());
            } else {
                self.follow_bands(&bands);
            }
        }
        if !first {
            // (Their options may have changed what they show.)
            self.dock_running = None;
            // Now, for the windows to move once, with the bars and the docks.
            self.place_docks();
            self.apply_added_rules(&added_rules);
            let ids: Vec<u64> = self.wm.windows.keys().copied().collect();
            for id in ids {
                self.decorate(Win::from_id(id), Some(id) == self.wm.focused);
            }
            self.borders.focus = self.wm.focused.map(Win::from_id);
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
        }
    }

    /// The Windows settings Wixen-Shell changes while it runs (taskbar, Snap, focus tracking,
    /// effects), from `cfg`. `all`: the Windows effects too (once: they do not depend on it).
    pub(super) fn apply_system(&self, cfg: &Config, all: bool) {
        if self.only_test {
            return;
        }
        // As little taskbar as possible: one, on the main monitor, auto-hidden, and hidden outright.
        taskbar::single_taskbar();
        taskbar::hide_taskbars();
        if taskbar::is_on_top() {
            let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
            let lines: Vec<String> = tr().taskbar_on_top.iter().map(|l| l.to_string()).collect();
            notify::show(&lines, notify::Kind::Error, area, 10);
        }
        if cfg.follow_mouse && cfg.disable_windows_focus_tracking {
            effects::change(effects::FOCUS_TRACKING);
        } else {
            effects::restore(effects::FOCUS_TRACKING);
        }
        if cfg.disable_windows_snap {
            effects::change(effects::SNAP);
        } else {
            effects::restore(effects::SNAP);
        }
        if cfg.hide_desktop_icons {
            recovery::hide_desktop_icons();
        } else {
            recovery::restore_desktop_icons();
        }
        if all {
            effects::change(effects::EFFECTS);
        }
        crate::sys::accent::apply(cfg);
        if cfg.breeze_cursor {
            crate::sys::cursors::apply(&self.theme, cfg);
        } else {
            crate::sys::cursors::restore();
        }
        crate::ui::pointer_blur::set_enabled(cfg.pointer_blur, cfg.pointer_blur_min_path);
        crate::sys::wallpaper::apply(&cfg.wallpaper);
    }

    // ── Classic Windows mode ─────────────────────────────────────────────────────────────────

    pub(super) fn toggle_classic(&mut self) {
        if self.classic {
            self.leave_classic();
        } else {
            self.enter_classic();
        }
    }

    /// Let go of everything, as on exit, but keep running: windows on hidden workspaces come
    /// back where they were, bars go, Windows gets its taskbar and settings back. Where each
    /// window was is saved (session) for `leave_classic`.
    pub(super) fn enter_classic(&mut self) {
        info!(
            "classic Windows mode: Wixen-Shell lets go of {} window(s)",
            self.wm.windows.len()
        );
        if !self.only_test {
            session::save(&self.wm);
        }
        self.anim.finish_now();
        self.open_hold = None;
        self.drag = None;
        self.wm.held = None;
        crate::ui::grab::hide();
        self.drop_preview.hide();
        launcher::hide_now();
        overview::hide_now();
        crate::ui::shelf::hide_all();
        crate::ui::gallery::hide();
        crate::ui::corner::hide();
        self.bars.remove();
        recovery::restore_all();
        self.classic = true;
        input::set_classic(true);
        input::set_managed(HashSet::new());
        input::set_close_hot(None);
        tray::set_classic(true);
        // A fresh state: nothing managed, nothing pending.
        self.reset_wm(self.mons.clone());
        self.parked.clear();
        self.stacking.topmost.clear();
        self.stacking.order.clear();
        self.borders.focus = None;
        self.borders.colors.clear();
        self.borders.fades.clear();
        self.opening.clear();
        self.closing.clear();
        self.extra_moves.clear();
        self.silent_new.clear();
        self.candidates.preplaced.clear();
        self.min_sizes.pending.clear();
        self.stacking.raise_at.clear();
        self.live.sent.clear();
        self.live.seen.clear();
        self.hover.pending = None;
        self.emptied = None;
        self.slides.clear();
        self.candidates.waiting.clear();
        self.stacking.pending = false;
        self.refresh_dims();
        let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
        notify::show(&[tr().classic_paused.into()], notify::Kind::Info, area, 2);
    }

    /// Take everything back, as on start: settings, bars, then every window, on the workspace
    /// it was on before the switch (session).
    pub(super) fn leave_classic(&mut self) {
        info!("classic Windows mode off: Wixen-Shell takes over again");
        self.classic = false;
        input::set_classic(false);
        tray::set_classic(false);
        veil::set_enabled(true);
        self.reset_wm(monitor::enumerate());
        let cfg = self.cfg.clone();
        self.apply_system(&cfg, true);
        self.check_theme();
        if self.bars_allowed && self.bars.configure(&self.cfg.bar, &self.mons) {
            // The bars reserve screen space: work areas changed.
            self.apply_monitors(self.monitors_now());
        }
        self.last_session_save = Instant::now();
        self.startup();
        let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
        notify::show(&[tr().active_again.into()], notify::Kind::Info, area, 2);
    }

    /// An empty window manager for these monitors (the config's layout options kept).
    pub(super) fn reset_wm(&mut self, mons: Vec<Monitor>) {
        if mons.is_empty() {
            return;
        }
        let keyed = monitor::areas(&mons);
        self.wm = Wm::new(&keyed, Default::default());
        set_wm_options(&mut self.wm, &self.cfg);
        if mons.iter().map(|m| m.work).ne(self.mons.iter().map(|m| m.work)) {
            let areas: Vec<Rect> = mons.iter().map(|m| self.cover(m)).collect();
            if let Err(e) = self.anim.set_areas(&areas) {
                warn!("overlays: {e:#}");
            }
            self.overlays = self.anim.overlay_wins().into_iter().collect();
        }
        self.park_x = mons.iter().map(|m| m.rect.right()).max().unwrap_or(0) + 200;
        self.mons = mons;
        self.monitor_watch.pending = None;
    }

    pub(super) fn check_config(&mut self) {
        // (Once the windows are in place: the disk takes its time, up to 30 ms now and then.)
        if self.anim.active() || self.last_config_check.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_config_check = Instant::now();
        if self.loaded.as_ref().is_some_and(|l| l.changed()) {
            // Editors often write in several steps: let the file settle.
            std::thread::sleep(Duration::from_millis(60));
            info!("config changed, reloading");
            self.load_config(false);
            return;
        }
        if self.classic {
            // (The session saved on entering classic mode is the one to keep.)
            return;
        }
        self.check_theme();
        // In case Wixen-Shell is killed: where the windows are, every few seconds.
        if !self.only_test && self.last_session_save.elapsed() >= Duration::from_secs(10) {
            self.last_session_save = Instant::now();
            session::save(&self.wm);
        }
    }

    /// Windows' accent colour or light / dark mode changed: recolour the bars, banner, borders. An accent
    /// colour comes little by little ([`recolor`]); not the other mode, half of it could not be read.
    pub(super) fn check_theme(&mut self) {
        let theme = crate::sys::theme::read();
        if theme == self.theme {
            return;
        }
        info!("Windows colours changed: {theme:?}");
        let fades = self.cfg.bar.animate && !self.classic && theme.light == self.theme.light;
        self.theme = theme;
        let colors = |c: &Config| [c.bar.accent, c.bar.background, c.active_border.unwrap_or(c.bar.accent)];
        let before = colors(&self.cfg);
        if let Some(loaded) = &self.loaded {
            crate::sys::theme::apply(&mut self.cfg, &loaded.parsed.config, &theme);
        }
        if fades {
            let pairs: Vec<_> = before.into_iter().zip(colors(&self.cfg)).collect();
            recolor::start(&pairs);
        }
        notify::set_style(&self.cfg.bar);
        crate::ui::panel::recolor(&self.cfg.bar);
        if self.bars_allowed && self.cfg.bar.enabled && self.bars.configure(&self.cfg.bar, &self.mons) {
            self.apply_monitors(self.monitors_now());
        }
        // Border colours (not as on another window: all the colours change together).
        self.borders.fades.clear();
        self.borders.colors.clear();
        let ids: Vec<u64> = self.wm.windows.keys().copied().collect();
        for id in ids {
            self.decorate(Win::from_id(id), Some(id) == self.wm.focused);
        }
        if !recolor::running() {
            self.recolor_pointers();
        }
    }

    /// The next image of the colours on their way ([`recolor`]).
    pub(super) fn recolor_frame(&mut self) {
        let over = recolor::frame();
        self.recolor_focused();
        // (Last: Windows takes them from files, long enough to hold an image up.)
        if over {
            self.recolor_pointers();
        }
    }

    fn recolor_pointers(&self) {
        if self.cfg.breeze_cursor && !self.only_test && !self.classic {
            crate::sys::cursors::apply(&self.theme, &self.cfg);
        }
    }
}
