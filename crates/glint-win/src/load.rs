//! How busy this PC is: its processor, its memory and its graphics card's memory, all programs together.

use crate::error::{CallError, Named};
use crate::text::wide;
use glint_num::size_u32;
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME, LUID};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory1,
};
use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::{HRESULT, PCWSTR};

/// An amount of memory, and how much of it is in use. Both in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    /// How much is in use.
    pub used: u64,
    /// How much there is.
    pub total: u64,
}

/// What this PC's processors had done together by one moment. How busy they were is told by two of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessorTimes {
    /// The time spent with nothing to do, in 100 ns.
    idle: u64,
    /// All of the time, the idle one included, in 100 ns.
    all: u64,
}

impl ProcessorTimes {
    /// The times until now.
    ///
    /// # Errors
    ///
    /// When Windows can't say.
    pub fn now() -> Result<Self, CallError> {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: the three times are locals, which the call writes.
        unsafe { GetSystemTimes(Some(&raw mut idle), Some(&raw mut kernel), Some(&raw mut user)) }
            .named("GetSystemTimes")?;
        Ok(Self {
            idle: ticks(idle),
            // Windows counts the idle time as the kernel's.
            all: ticks(kernel).saturating_add(ticks(user)),
        })
    }

    /// The share of the time since `earlier` that the processors were busy, in whole percent. None when no time has
    /// passed.
    #[must_use]
    pub fn busy_since(self, earlier: Self) -> Option<u8> {
        let all = self.all.checked_sub(earlier.all).filter(|all| *all > 0)?;
        let idle = self.idle.saturating_sub(earlier.idle).min(all);
        percent(all - idle, all)
    }
}

/// `part` of `whole` in whole percent, to the nearest. None of nothing.
fn percent(part: u64, whole: u64) -> Option<u8> {
    let (part, whole) = (u128::from(part.min(whole)), u128::from(whole));
    let rounded = (part * 200 + whole).checked_div(whole * 2)?;
    u8::try_from(rounded).ok()
}

impl Memory {
    /// The share that is in use, in whole percent.
    #[must_use]
    pub fn percent(self) -> u8 {
        percent(self.used, self.total).unwrap_or(0)
    }
}

/// A time that Windows gives in two halves.
fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// This PC's memory, as Task Manager counts it.
///
/// # Errors
///
/// When Windows can't say.
pub fn memory() -> Result<Memory, CallError> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_u32::<MEMORYSTATUSEX>(),
        ..Default::default()
    };
    // SAFETY: `status` is a local with its size set, as the call requires, which it writes.
    unsafe { GlobalMemoryStatusEx(&raw mut status) }.named("GlobalMemoryStatusEx")?;
    Ok(Memory {
        used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        total: status.ullTotalPhys,
    })
}

/// From how much memory of its own a graphics card is told by that. One with less is part of the processor, and works in
/// the PC's memory.
const OWN_MEMORY: u64 = 512 << 20;

/// The graphics card whose memory is told, and how Windows counts that.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Card {
    /// What the names of its counters begin with, in lower case.
    name: String,
    total: u64,
    counter: &'static str,
}

/// Of this PC's graphics cards the one with the most memory of its own. None without a graphics card (a server, a
/// virtual machine).
fn card() -> Option<Card> {
    // SAFETY: no pointers; the factory is counted.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok()?;
    (0..)
        // SAFETY: the factory lives, and an index past the last card is an error.
        .map_while(|nth| unsafe { factory.EnumAdapters1(nth) }.ok())
        // SAFETY: the adapter lives; what it says comes back by value.
        .filter_map(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .filter(|card| card.Flags & software_flag() == 0)
        .map(|card| {
            let own = u64::try_from(card.DedicatedVideoMemory).unwrap_or(u64::MAX);
            let shared = u64::try_from(card.SharedSystemMemory).unwrap_or(u64::MAX);
            card_of(card.AdapterLuid, own, shared)
        })
        .max_by_key(|(own, _)| *own)
        .map(|(_, card)| card)
}

/// The flag of a card that is only a program.
fn software_flag() -> u32 {
    u32::try_from(DXGI_ADAPTER_FLAG_SOFTWARE.0).unwrap_or_default()
}

/// The card with this number, with how much memory of its own it has.
fn card_of(number: LUID, own: u64, shared: u64) -> (u64, Card) {
    let (total, counter) = if own >= OWN_MEMORY {
        (own, r"\GPU Adapter Memory(*)\Dedicated Usage")
    } else {
        (shared, r"\GPU Adapter Memory(*)\Shared Usage")
    };
    let name = format!("luid_0x{:08x}_0x{:08x}_", number.HighPart, number.LowPart);
    (own, Card { name, total, counter })
}

/// The memory of this PC's graphics card, read again and again. The card is looked up once.
#[derive(Debug)]
pub struct GraphicsMemory {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    card: Card,
}

// SAFETY: a query belongs to no thread. `read` takes it by `&mut` and `drop` ends it, so it is used by one at a time.
unsafe impl Send for GraphicsMemory {}

impl GraphicsMemory {
    /// None on a PC without a graphics card.
    ///
    /// # Errors
    ///
    /// When Windows doesn't count the memory of graphics cards: its counters are switched off or damaged.
    pub fn new() -> Result<Option<Self>, CallError> {
        let Some(card) = card() else {
            return Ok(None);
        };
        let mut query = PDH_HQUERY::default();
        // SAFETY: no source is live counters, and `query` is a local, which the call writes.
        let opened = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &raw mut query) };
        told(opened, "PdhOpenQueryW")?;
        // From here on dropping it closes the query.
        let mut this = Self {
            query,
            counter: PDH_HCOUNTER::default(),
            card,
        };
        let path = wide(this.card.counter);
        // SAFETY: the query is open, the path is text that ends in a zero and outlives the call, and the counter is a
        // field that the call writes. The query owns the counter.
        let added = unsafe { PdhAddEnglishCounterW(this.query, PCWSTR(path.as_ptr()), 0, &raw mut this.counter) };
        told(added, "PdhAddEnglishCounterW")?;
        Ok(Some(this))
    }

    /// The card's memory now.
    ///
    /// # Errors
    ///
    /// When Windows has no count of it.
    pub fn read(&mut self) -> Result<Memory, CallError> {
        // SAFETY: the query is open until drop.
        let collected = unsafe { PdhCollectQueryData(self.query) };
        told(collected, "PdhCollectQueryData")?;
        let used = self
            .counts()?
            .into_iter()
            .filter(|(name, _)| name.to_ascii_lowercase().starts_with(&self.card.name))
            .fold(0_u64, |sum, (_, count)| sum.saturating_add(count));
        Ok(Memory {
            used: used.min(self.card.total),
            total: self.card.total,
        })
    }

    /// The bytes that each part of each card has in use, by its name.
    ///
    /// # Errors
    ///
    /// When Windows can't give them.
    fn counts(&self) -> Result<Vec<(String, u64)>, CallError> {
        const CALL: &str = "PdhGetFormattedCounterArrayW";
        let (mut bytes, mut count) = (0_u32, 0_u32);
        // SAFETY: the counter is the open query's. With no room given, the call only writes the two locals.
        let asked =
            unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_LARGE, &raw mut bytes, &raw mut count, None) };
        if asked != PDH_MORE_DATA {
            return told(asked, CALL).map(|()| Vec::new());
        }
        // The names stand behind the items, in the same room: it is made of items, so that they are aligned.
        let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let room = usize::try_from(bytes).unwrap_or_default().div_ceil(item);
        let mut items = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); room];
        // SAFETY: `items` has room for at least `bytes` bytes, and the two locals are written.
        let read = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_LARGE,
                &raw mut bytes,
                &raw mut count,
                Some(items.as_mut_ptr()),
            )
        };
        told(read, CALL)?;
        let counted = usize::try_from(count).unwrap_or_default();
        Ok(items
            .iter()
            .take(counted)
            .filter(|item| matches!(item.FmtValue.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA))
            .filter_map(|item| {
                // SAFETY: the call wrote `counted` items, each with a name in `items` that ends in a zero.
                let name = unsafe { item.szName.to_string() }.ok()?;
                // SAFETY: the value was asked for as a large number, which is the part of the union that is set.
                let bytes = unsafe { item.FmtValue.Anonymous.largeValue };
                Some((name, u64::try_from(bytes).unwrap_or_default()))
            })
            .collect())
    }
}

impl Drop for GraphicsMemory {
    fn drop(&mut self) {
        // SAFETY: the query is open, and nothing uses it or its counter afterwards.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// What a performance counter call answered.
///
/// # Errors
///
/// When it is anything but that it went well.
fn told(status: u32, call: &'static str) -> Result<(), CallError> {
    if status == ERROR_SUCCESS.0 {
        return Ok(());
    }
    // Its codes are of the kind that COM's errors are; the plain Windows errors among them become one.
    let code = if status >> 31 == 1 {
        HRESULT(status.cast_signed())
    } else {
        windows::Win32::Foundation::WIN32_ERROR(status).to_hresult()
    };
    code.ok().named(call)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processors_are_as_busy_as_they_werent_idle() {
        let at = |idle, all| ProcessorTimes { idle, all };
        assert_eq!(at(175, 200).busy_since(at(100, 100)), Some(25));
        assert_eq!(at(200, 200).busy_since(at(100, 100)), Some(0));
        assert_eq!(at(100, 200).busy_since(at(100, 100)), Some(100));
        // Windows counts the idle time a little apart from the rest: never more than all of it.
        assert_eq!(at(205, 200).busy_since(at(100, 100)), Some(0));
        assert_eq!(at(100, 100).busy_since(at(100, 100)), None, "no time has passed");
    }

    #[test]
    fn a_share_is_rounded_to_the_nearest_percent() {
        let of = |used, total| Memory { used, total }.percent();
        assert_eq!((of(0, 1000), of(4, 1000), of(5, 1000)), (0, 0, 1));
        assert_eq!((of(996, 1000), of(1000, 1000), of(2000, 1000)), (100, 100, 100));
        assert_eq!(of(0, 0), 0);
        assert_eq!(of(u64::MAX, u64::MAX), 100);
    }

    #[test]
    fn windows_tells_the_processors_times_and_the_memory() {
        let first = ProcessorTimes::now().expect("the times");
        std::thread::sleep(std::time::Duration::from_millis(60));
        let busy = ProcessorTimes::now().expect("the times").busy_since(first);
        assert!(busy.is_none_or(|busy| busy <= 100));
        let memory = memory().expect("the memory");
        assert!(memory.used > 0 && memory.used < memory.total, "{memory:?}");
    }

    #[test]
    fn a_card_with_memory_of_its_own_is_told_by_that_and_another_by_the_pcs() {
        let number = LUID {
            LowPart: 0xD3F5,
            HighPart: 0,
        };
        let (_, card) = card_of(number, 8 << 30, 16 << 30);
        assert_eq!(
            (card.total, card.name.as_str()),
            (8 << 30, "luid_0x00000000_0x0000d3f5_")
        );
        assert!(card.counter.ends_with("Dedicated Usage"));
        let (own, card) = card_of(number, 128 << 20, 16 << 30);
        assert_eq!((own, card.total), (128 << 20, 16 << 30));
        assert!(card.counter.ends_with("Shared Usage"));
    }

    /// A PC may have no graphics card (a build server), and its counters may be off: then there is nothing to tell, and
    /// that is all.
    #[test]
    fn the_graphics_cards_memory_is_read_where_there_is_one() {
        if let Ok(Some(mut graphics)) = GraphicsMemory::new()
            && let Ok(memory) = graphics.read()
        {
            assert!(memory.used <= memory.total, "{memory:?}");
        }
    }
}
