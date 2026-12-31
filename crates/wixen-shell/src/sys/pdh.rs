//! Windows' performance counters, under their English names.

use windows::core::PCWSTR;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};

/// Counters read together: `N` of them, in the order they were asked for.
pub struct Counters<const N: usize> {
    query: PDH_HQUERY,
    /// None: this computer lacks it.
    counters: [Option<PDH_HCOUNTER>; N],
    /// They have been read once: a figure is what happened between two readings.
    begun: bool,
}

impl<const N: usize> Counters<N> {
    /// None: this computer has none of them.
    pub fn open(paths: [PCWSTR; N]) -> Option<Self> {
        let mut opened = Counters {
            query: PDH_HQUERY::default(),
            counters: [None; N],
            begun: false,
        };
        // SAFETY: writes the handles, closed with `opened`.
        unsafe {
            if PdhOpenQueryW(None, 0, &mut opened.query) != 0 {
                return None;
            }
            opened.counters = paths.map(|path| {
                let mut counter = PDH_HCOUNTER::default();
                (PdhAddEnglishCounterW(opened.query, path, 0, &mut counter) == 0).then_some(counter)
            });
        }
        opened.counters.iter().any(Option::is_some).then_some(opened)
    }

    /// Read them all; false the first time, or when they cannot be read: there is no figure then.
    pub fn collect(&mut self) -> bool {
        // SAFETY: our own query.
        unsafe { PdhCollectQueryData(self.query) == 0 && std::mem::replace(&mut self.begun, true) }
    }

    /// The figure of counter `i`.
    pub fn value(&self, i: usize) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: writes `value`, a number as asked for.
        unsafe {
            let ok = PdhGetFormattedCounterValue(self.counters[i]?, PDH_FMT_DOUBLE, None, &mut value) == 0;
            (ok && valid(&value)).then_some(value.Anonymous.doubleValue)
        }
    }

    /// The figure of counter `i`, in bytes or in bytes a second.
    pub fn bytes(&self, i: usize) -> Option<u64> {
        self.value(i).map(|v| v.max(0.0) as u64)
    }

    /// The figures of counter `i`, whose path has a `*`, by the name of what they are about.
    pub fn values(&self, i: usize) -> Option<Vec<(String, f64)>> {
        let counter = self.counters[i]?;
        // SAFETY: the buffer has the size and the alignment asked for, and holds the names its items
        // point to.
        unsafe {
            let (mut size, mut count) = (0u32, 0u32);
            let array = |size: &mut u32, count: &mut u32, to| {
                PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, size, count, to)
            };
            if array(&mut size, &mut count, None) != PDH_MORE_DATA {
                return None;
            }
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if array(&mut size, &mut count, Some(items)) != 0 {
                return None;
            }
            let items = std::slice::from_raw_parts(items, count as usize);
            let read = items.iter().filter(|i| valid(&i.FmtValue));
            let read = read.filter_map(|i| Some((i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue)));
            Some(read.collect())
        }
    }
}

fn valid(value: &PDH_FMT_COUNTERVALUE) -> bool {
    [PDH_CSTATUS_VALID_DATA, PDH_CSTATUS_NEW_DATA].contains(&value.CStatus)
}

impl<const N: usize> Drop for Counters<N> {
    fn drop(&mut self) {
        // SAFETY: closed once; one that `open` could not open is refused.
        unsafe { PdhCloseQuery(self.query) };
    }
}
