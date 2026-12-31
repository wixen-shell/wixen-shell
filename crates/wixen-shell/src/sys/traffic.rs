//! What goes through the network and the disks, for the dashboard.

use std::collections::HashMap;
use std::time::Instant;

use windows::core::w;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2};

use crate::sys::pdh::Counters;
use crate::sys::stats::History;
use crate::sys::watch::{Reader, Watch};

/// From when someone looks.
pub static WATCH: Watch<Meters> = Watch::new("wixen-traffic");

#[derive(Clone, Debug, Default)]
pub struct Traffic {
    /// Bytes a second, received and sent.
    pub down: History,
    pub up: History,
    /// Bytes received and sent since someone looks.
    pub total: (u64, u64),
    /// Bytes a second read from the disks and written to them; None when Windows does not tell.
    pub disks: Option<(u64, u64)>,
}

#[derive(Default)]
pub struct Meters {
    disks: Option<Counters<2>>,
    /// The bytes that went through each network card at the last reading: received, sent.
    cards: HashMap<u64, (u64, u64)>,
    at: Option<Instant>,
}

impl Reader for Meters {
    type Read = Traffic;

    fn open() -> Option<Self> {
        Some(Meters {
            disks: Counters::open([
                w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"),
                w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec"),
            ]),
            ..Default::default()
        })
    }

    fn read(&mut self, read: &mut Traffic) -> bool {
        if let Some(disks) = &mut self.disks {
            let known = disks.collect();
            read.disks = known.then(|| Some((disks.bytes(0)?, disks.bytes(1)?))).flatten();
        }
        let now = Instant::now();
        let Some(cards) = cards() else { return false };
        let (down, up) = passed(&self.cards, &cards);
        self.cards = cards;
        let Some(before) = self.at.replace(now) else {
            return false;
        };
        let seconds = (now - before).as_secs_f64().max(0.001);
        read.down.push(now, down as f64 / seconds);
        read.up.push(now, up as f64 / seconds);
        read.total.0 += down;
        read.total.1 += up;
        true
    }
}

/// The bytes that went through the cards between two readings. One that was not there counts from
/// now on: what went through it before is not of this time.
fn passed(before: &HashMap<u64, (u64, u64)>, now: &HashMap<u64, (u64, u64)>) -> (u64, u64) {
    let cards = now.iter().filter_map(|(id, now)| Some((before.get(id)?, now)));
    cards.fold((0, 0), |sum, (before, now)| {
        (
            sum.0 + now.0.saturating_sub(before.0),
            sum.1 + now.1.saturating_sub(before.1),
        )
    })
}

/// The bytes received and sent by each network card since it is on, by its id. Only real ones: what
/// goes through a virtual one (a VPN's) goes through one of them too, and Windows lists each again
/// for every filter on it.
fn cards() -> Option<HashMap<u64, (u64, u64)>> {
    const HARDWARE: u8 = 1;
    const FILTER: u8 = 2;
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: the table is read as long as it says it is, then freed.
    unsafe {
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return None;
        }
        let first: *const MIB_IF_ROW2 = (&raw const (*table).Table).cast();
        let rows = std::slice::from_raw_parts(first, (*table).NumEntries as usize);
        let real = rows
            .iter()
            .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & (HARDWARE | FILTER) == HARDWARE);
        let cards = real
            .map(|r| (r.InterfaceLuid.Value, (r.InOctets, r.OutOctets)))
            .collect();
        FreeMibTable(table.cast());
        Some(cards)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_went_through_meanwhile_counts() {
        let cards = |list: &[(u64, u64, u64)]| list.iter().map(|(id, i, o)| (*id, (*i, *o))).collect();
        let before = cards(&[(1, 100, 10), (2, 500, 50)]);
        assert_eq!(passed(&before, &cards(&[(1, 130, 14), (2, 500, 51)])), (30, 5));
        // Plugged in meanwhile, with all it received before; unplugged; its counters start again.
        assert_eq!(passed(&before, &cards(&[(1, 101, 10), (3, 9_000, 900)])), (1, 0));
        assert_eq!(passed(&before, &cards(&[(1, 5, 1), (2, 501, 50)])), (1, 0));
        assert_eq!(passed(&HashMap::new(), &before), (0, 0));
    }
}
