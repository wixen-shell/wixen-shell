//! `flashwatch` (script command): every frame the compositor presents on a monitor, through
//! desktop duplication, checked for flashes. The test windows are solid colors (`testwin`):
//! a window's color showing up for 1 to 3 frames (or vanishing for that long) between two
//! frames that agree is a flash, and so is a burst of black (an empty overlay, a surface not
//! repainted yet). Smooth animations never trip it: their consecutive frames differ by one
//! step, never come back.

use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::*;
use wixen_core::geom::Rect;

use crate::dev::testwin::COLORS;
use crate::sys::win::rect_from;

/// Every STEP-th pixel each way is looked at.
const STEP: usize = 4;
/// A window's region "moved" between two frames when an edge differs by more (sampled pixels).
const MOVED: i32 = 3;
/// A color seen on fewer sampled pixels is noise (antialiasing, blends).
const MIN_PIXELS: usize = 40;
/// Matching pixels a row or column needs to be an edge of a window's region.
const EDGE_PIXELS: u32 = 3;
/// Longest flash looked for, in frames.
const MAX_FLASH: usize = 3;

/// One window color in one frame: its sampled pixel count and bounding box (sampled pixels).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Seen {
    count: usize,
    bbox: (i32, i32, i32, i32),
}

struct Frame {
    /// Since the watch started.
    ms: f64,
    colors: Vec<Option<Seen>>,
    black: usize,
    /// The sampled frame (BGR), kept to save the faulty ones.
    px: Vec<u8>,
}

/// Desktop duplication of the output covering `area`.
struct Dup {
    ctx: ID3D11DeviceContext,
    device: ID3D11Device,
    dup: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    area: Rect,
}

impl Dup {
    fn new(area: Rect) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut i = 0;
            while let Ok(adapter) = factory.EnumAdapters1(i) {
                i += 1;
                let mut j = 0;
                while let Ok(output) = adapter.EnumOutputs(j) {
                    j += 1;
                    let desc = output.GetDesc()?;
                    let r = rect_from(desc.DesktopCoordinates);
                    if !r.contains(area.x + area.w / 2, area.y + area.h / 2) {
                        continue;
                    }
                    let (mut device, mut ctx) = (None, None);
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_FLAG(0),
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut ctx),
                    )?;
                    let device = device.context("no D3D11 device")?;
                    let dup = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
                    return Ok(Self {
                        ctx: ctx.context("no D3D11 context")?,
                        device,
                        dup,
                        staging: None,
                        area: r,
                    });
                }
            }
        }
        bail!("no output covers {area:?}")
    }

    /// The next presented frame (sampled, BGR), its width and how many presents it sums up
    /// (more than 1: frames were missed), or None after `wait_ms` with none.
    fn next(&mut self, wait_ms: u32) -> Result<Option<(Vec<u8>, usize, u32)>> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            if let Err(e) = self.dup.AcquireNextFrame(wait_ms, &mut info, &mut res) {
                if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                    return Ok(None);
                }
                return Err(e.into());
            }
            let out = self.copy(res);
            let _ = self.dup.ReleaseFrame();
            // (Only the mouse moved: not a new image.)
            if info.LastPresentTime == 0 {
                return Ok(None);
            }
            out.map(|(px, w)| Some((px, w, info.AccumulatedFrames)))
        }
    }

    unsafe fn copy(&mut self, res: Option<IDXGIResource>) -> Result<(Vec<u8>, usize)> {
        let tex: ID3D11Texture2D = res.context("no frame")?.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);
        if self.staging.is_none() {
            let sd = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut t = None;
            self.device.CreateTexture2D(&sd, None, Some(&mut t))?;
            self.staging = t;
        }
        let staging = self.staging.as_ref().context("no staging texture")?;
        self.ctx.CopyResource(staging, &tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let (w, h) = (desc.Width as usize, desc.Height as usize);
        let sw = w.div_ceil(STEP);
        let mut px = Vec::with_capacity(sw * h.div_ceil(STEP) * 3);
        let base = map.pData as *const u8;
        for y in (0..h).step_by(STEP) {
            let row = base.add(y * map.RowPitch as usize);
            for x in (0..w).step_by(STEP) {
                let p = row.add(x * 4);
                px.extend_from_slice(&[*p, *p.add(1), *p.add(2)]);
            }
        }
        self.ctx.Unmap(staging, 0);
        Ok((px, sw))
    }
}

fn classify(px: &[u8], w: usize, ms: f64) -> Frame {
    // (B, G, R) of each test window color (COLORREF is 0x00BBGGRR).
    let refs: Vec<[u8; 3]> = COLORS
        .iter()
        .map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8])
        .collect();
    let h = px.len() / 3 / w.max(1);
    // Per color, how many of its pixels each row and column has: its region's edges are the
    // first / last rows and columns with a few (a stray matching pixel moves no edge).
    let mut rows = vec![vec![0u32; h]; refs.len()];
    let mut cols = vec![vec![0u32; w]; refs.len()];
    let mut counts = vec![0usize; refs.len()];
    let mut black = 0;
    for (i, p) in px.as_chunks::<3>().0.iter().enumerate() {
        if p[0] < 6 && p[1] < 6 && p[2] < 6 {
            black += 1;
            continue;
        }
        let Some(k) = refs
            .iter()
            .position(|c| c.iter().zip(p).all(|(a, b)| a.abs_diff(*b) <= 6))
        else {
            continue;
        };
        rows[k][i / w] += 1;
        cols[k][i % w] += 1;
        counts[k] += 1;
    }
    let edges = |v: &[u32]| {
        let first = v.iter().position(|n| *n >= EDGE_PIXELS)?;
        let last = v.iter().rposition(|n| *n >= EDGE_PIXELS)?;
        Some((first as i32, last as i32))
    };
    let colors: Vec<Option<Seen>> = (0..refs.len())
        .map(|k| {
            let (top, bottom) = edges(&rows[k])?;
            let (left, right) = edges(&cols[k])?;
            (counts[k] >= MIN_PIXELS).then_some(Seen {
                count: counts[k],
                bbox: (left, top, right, bottom),
            })
        })
        .collect();
    Frame {
        ms,
        colors,
        black,
        px: px.to_vec(),
    }
}

fn same(a: Option<Seen>, b: Option<Seen>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let (p, q) = (a.bbox, b.bbox);
            (p.0 - q.0).abs() <= MOVED
                && (p.1 - q.1).abs() <= MOVED
                && (p.2 - q.2).abs() <= MOVED
                && (p.3 - q.3).abs() <= MOVED
        }
        _ => false,
    }
}

/// Runs of 1..=MAX_FLASH frames that differ from the frames around them while those agree:
/// (first frame, length, what).
fn flashes(frames: &[Frame], area_px: usize) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let n = frames.len();
    for k in 0..COLORS.len() {
        // A window fading in or out matches its color only in part, depending on what is behind
        // it: less than a quarter of its most seen size counts as not there.
        let full = frames
            .iter()
            .filter_map(|f| f.colors[k])
            .map(|s| s.count)
            .max()
            .unwrap_or(0);
        let at = |j: usize| frames[j].colors[k].filter(|s| s.count * 4 >= full);
        let mut i = 1;
        while i < n {
            let before = at(i - 1);
            let hit = (1..=MAX_FLASH).find(|&len| {
                let after = at((i + len).min(n - 1));
                i + len < n && same(before, after) && (i..i + len).all(|j| !same(before, at(j)) && !same(after, at(j)))
            });
            match hit {
                Some(len) => {
                    let what = match (before, at(i)) {
                        (None, Some(s)) => format!("window {k} appears at {:?}", s.bbox),
                        (Some(_), None) => format!("window {k} vanishes"),
                        (_, s) => format!("window {k} jumps to {:?}", s.map(|s| s.bbox)),
                    };
                    out.push((i, len, what));
                    i += len;
                }
                None => i += 1,
            }
        }
    }
    // Black bursts: more than 1% of the monitor turning black for a few frames.
    let limit = area_px / 100;
    let mut i = 1;
    while i < n {
        let base = frames[i - 1].black;
        let hit = (1..=MAX_FLASH).find(|&len| {
            i + len < n
                && frames[i + len].black.abs_diff(base) < limit
                && (i..i + len).all(|j| frames[j].black > base + limit)
        });
        match hit {
            Some(len) => {
                out.push((i, len, format!("black burst ({} sampled px)", frames[i].black - base)));
                i += len;
            }
            None => i += 1,
        }
    }
    out.sort_by_key(|f| f.0);
    out
}

/// Watch the monitor covering `area` for `ms`, then log the flashes found (label for the log)
/// and save their frames in %TEMP%\wixen-flash.
pub fn watch(area: Rect, ms: u64, label: &str) -> Result<usize> {
    let mut dup = Dup::new(area)?;
    let t0 = Instant::now();
    let mut frames = Vec::new();
    let mut width = 0;
    let mut missed = 0;
    while t0.elapsed() < Duration::from_millis(ms) {
        if let Some((px, w, acc)) = dup.next(50)? {
            width = w;
            missed += acc.saturating_sub(1);
            let f = classify(&px, w, t0.elapsed().as_secs_f64() * 1000.0);
            let seen: Vec<String> = f
                .colors
                .iter()
                .enumerate()
                .filter_map(|(k, c)| c.map(|s| format!("w{k} {:?} {}", s.bbox, s.count)))
                .collect();
            tracing::debug!(
                "flashwatch {label} +{:.0} ms x{acc}: black {} | {}",
                f.ms,
                f.black,
                seen.join(" | ")
            );
            frames.push(f);
        }
    }
    let area_px = frames.first().map_or(0, |f| f.px.len() / 3);
    let found = flashes(&frames, area_px);
    let steps: Vec<f64> = frames.windows(2).map(|w| w[1].ms - w[0].ms).collect();
    let max_step = steps.iter().copied().fold(0.0, f64::max);
    tracing::info!(
        "flashwatch {label}: {} frames over {ms} ms ({missed} missed, longest gap {max_step:.0} ms), {} flash(es) on {:?}",
        frames.len(),
        found.len(),
        dup.area
    );
    let dir = std::env::temp_dir().join("wixen-flash");
    let _ = std::fs::create_dir_all(&dir);
    for (n, (i, len, what)) in found.iter().enumerate() {
        tracing::info!("flashwatch {label}: +{:.0} ms, {len} frame(s): {what}", frames[*i].ms);
        if n < 6 {
            let f = &frames[*i];
            let h = f.px.len() / 3 / width.max(1);
            let bgra: Vec<u8> =
                f.px.as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2], 255])
                    .collect();
            let path = dir.join(format!("{label}-{n}.bmp"));
            let _ = crate::sys::capture::write_bmp(width as i32, h as i32, &bgra, &path);
        }
    }
    Ok(found.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(win: Option<(i32, i32, i32, i32)>, black: usize) -> Frame {
        let mut colors = vec![None; COLORS.len()];
        colors[0] = win.map(|bbox| Seen { count: 500, bbox });
        Frame {
            ms: 0.0,
            colors,
            black,
            px: Vec::new(),
        }
    }

    #[test]
    fn a_smooth_move_is_no_flash() {
        let frames: Vec<Frame> = (0..20).map(|i| frame(Some((i * 5, 0, i * 5 + 100, 80)), 0)).collect();
        assert!(flashes(&frames, 10_000).is_empty());
    }

    #[test]
    fn a_window_that_stays_where_it_went_is_no_flash() {
        // The top of a window whose kept picture fades: its title bar is back at its height.
        let frames: Vec<Frame> = [17, 17, 21, 21, 20, 20]
            .map(|top| frame(Some((0, top, 100, 140)), 0))
            .into();
        assert!(flashes(&frames, 10_000).is_empty());
    }

    #[test]
    fn a_window_seen_for_one_frame_before_its_pop_in_is_a_flash() {
        let mut frames: Vec<Frame> = (0..5).map(|_| frame(None, 0)).collect();
        frames[2] = frame(Some((10, 10, 200, 150)), 0);
        frames.extend((0..5).map(|i| frame(Some((300 - i, 0, 400 + i, 90)), 0)));
        let f = flashes(&frames, 10_000);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].0, f[0].1), (2, 1));
    }

    #[test]
    fn a_black_burst_is_a_flash_but_a_lasting_change_is_not() {
        let mut frames: Vec<Frame> = (0..8).map(|_| frame(None, 10)).collect();
        frames[3] = frame(None, 900);
        frames[4] = frame(None, 900);
        assert_eq!(flashes(&frames, 10_000).len(), 1);
        let lasting: Vec<Frame> = (0..8).map(|i| frame(None, if i < 4 { 10 } else { 900 })).collect();
        assert!(flashes(&lasting, 10_000).is_empty());
    }
}
