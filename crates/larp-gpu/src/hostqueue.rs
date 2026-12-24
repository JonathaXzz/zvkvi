//! A host queue whose calls can be kept back for a while.
//!
//! The swap chain of a frame generator sends work of its own to the graphics queue inside `Present`, and makes the caller
//! wait there for most of a frame. While a thread of ours is in that call (`crate::presentahead`), what the layer sends
//! to the queue is kept here in the order it came, and handed over as soon as the call is back: the card gets the same
//! calls in the same order as if every one of them had been made after the present.
//!
//! What is kept is only the calls. Values of fences are counted on as they are given, so another queue, or a thread, may
//! already wait for one whose signal is still kept: it comes with the hand-over. Nothing that `Present` waits for may
//! wait for such a value.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;

/// An `UpdateTileMappings` of one resource and heap (`heap` `None`: to NULL): as many `coords` as `sizes`, as many
/// `offsets` as `counts` and, where there are any, `flags`.
pub(crate) struct Tiles {
    pub(crate) resource: ID3D12Resource,
    pub(crate) heap: Option<ID3D12Heap>,
    pub(crate) coords: Vec<D3D12_TILED_RESOURCE_COORDINATE>,
    pub(crate) sizes: Vec<D3D12_TILE_REGION_SIZE>,
    pub(crate) flags: Option<Vec<D3D12_TILE_RANGE_FLAGS>>,
    pub(crate) offsets: Vec<u32>,
    pub(crate) counts: Vec<u32>,
}

/// A call kept for later, with references of its own to what it names.
enum Call {
    Lists(Vec<Option<ID3D12CommandList>>),
    Signal(ID3D12Fence, u64),
    Wait(ID3D12Fence, u64),
    Tiles(Tiles),
    /// Something of ours that goes by where the queue is.
    Then(Box<dyn FnOnce() + Send>),
}

#[derive(Default)]
struct Line {
    kept: bool,
    calls: VecDeque<Call>,
}

pub(crate) struct HostQueue {
    raw: ID3D12CommandQueue,
    line: Mutex<Line>,
}

// SAFETY: a D3D12 queue, lists, fences, heaps and resources: free-threaded, and references to them may be let go of on
// any thread.
unsafe impl Send for HostQueue {}
// SAFETY: as above; the line is behind its lock.
unsafe impl Sync for HostQueue {}

impl HostQueue {
    pub(crate) fn new(raw: ID3D12CommandQueue) -> HostQueue {
        HostQueue { raw, line: Mutex::default() }
    }

    /// The queue itself: to ask it something, or to make a swap chain on it. Work given to it directly would not be in
    /// order with what is kept.
    pub(crate) fn raw(&self) -> &ID3D12CommandQueue {
        &self.raw
    }

    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps `call` for later if calls are kept now; whether it did.
    fn keep(&self, call: impl FnOnce() -> Call) -> bool {
        let mut line = self.line();
        if line.kept {
            line.calls.push_back(call());
        }
        line.kept
    }

    /// # Safety
    /// As `ExecuteCommandLists`. What the lists name lives until the queue has run them.
    pub(crate) unsafe fn execute(&self, lists: &[Option<ID3D12CommandList>]) {
        if !self.keep(|| Call::Lists(lists.to_vec())) {
            // SAFETY: the caller's.
            unsafe { self.raw.ExecuteCommandLists(lists) };
        }
    }

    pub(crate) fn signal(&self, fence: &ID3D12Fence, value: u64) -> windows::core::Result<()> {
        if self.keep(|| Call::Signal(fence.clone(), value)) {
            return Ok(());
        }
        // SAFETY: live objects.
        unsafe { self.raw.Signal(fence, value) }
    }

    pub(crate) fn wait(&self, fence: &ID3D12Fence, value: u64) -> windows::core::Result<()> {
        if self.keep(|| Call::Wait(fence.clone(), value)) {
            return Ok(());
        }
        // SAFETY: live objects.
        unsafe { self.raw.Wait(fence, value) }
    }

    /// # Safety
    /// As `UpdateTileMappings`: the regions lie in the resource and the ranges in the heap.
    pub(crate) unsafe fn map_tiles(&self, tiles: Tiles) {
        let mut line = self.line();
        if line.kept {
            line.calls.push_back(Call::Tiles(tiles));
            return;
        }
        drop(line);
        self.map(&tiles);
    }

    fn map(&self, tiles: &Tiles) {
        let Tiles { resource, heap, coords, sizes, flags, offsets, counts } = tiles;
        assert!(coords.len() == sizes.len() && offsets.len() == counts.len());
        assert!(flags.as_ref().is_none_or(|flags| flags.len() == counts.len()));
        // SAFETY: arrays as long as said (just looked at); live objects; the rest is `map_tiles`' caller's.
        unsafe {
            self.raw.UpdateTileMappings(
                resource,
                coords.len() as u32,
                Some(coords.as_ptr()),
                Some(sizes.as_ptr()),
                heap.as_ref(),
                counts.len() as u32,
                flags.as_ref().map(|flags| flags.as_ptr()),
                Some(offsets.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }

    /// Does `then` once everything given so far is on the queue: now, unless calls are kept.
    pub(crate) fn then(&self, then: impl FnOnce() + Send + 'static) {
        let mut line = self.line();
        if line.kept {
            line.calls.push_back(Call::Then(Box::new(then)));
            return;
        }
        drop(line);
        then();
    }

    /// Everything given from here on is kept until [`HostQueue::let_go`].
    pub(crate) fn hold(&self) {
        self.line().kept = true;
    }

    /// Hands over what was kept, in order, and behind it what comes meanwhile; from there on calls go to the queue as
    /// they come. How many there were.
    pub(crate) fn let_go(&self) -> usize {
        let mut handed = 0;
        loop {
            let call = {
                let mut line = self.line();
                let Some(call) = line.calls.pop_front() else {
                    line.kept = false;
                    return handed;
                };
                call
            };
            // Not under the lock: who gives the next one does not wait for this one.
            self.hand_over(call);
            handed += 1;
        }
    }

    fn hand_over(&self, call: Call) {
        let done = match call {
            Call::Lists(lists) => {
                // SAFETY: `execute`'s caller's.
                unsafe { self.raw.ExecuteCommandLists(&lists) };
                Ok(())
            }
            // SAFETY: live objects.
            Call::Signal(fence, value) => unsafe { self.raw.Signal(&fence, value) },
            // SAFETY: as above.
            Call::Wait(fence, value) => unsafe { self.raw.Wait(&fence, value) },
            Call::Tiles(tiles) => {
                self.map(&tiles);
                Ok(())
            }
            Call::Then(then) => {
                then();
                Ok(())
            }
        };
        if let Err(e) = done {
            crate::host::fail(format_args!("a host queue did not take a signal or a wait kept behind a present ({e})"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn on_warp() -> Option<(ID3D12Device, HostQueue)> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain object creation.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            let warp: IDXGIAdapter = factory.EnumWarpAdapter().ok()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
            let device = device?;
            let queue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .ok()?;
            Some((device, HostQueue::new(queue)))
        }
    }

    fn reached(fence: &ID3D12Fence, value: u64) {
        // SAFETY: a live fence; with no event the call waits.
        unsafe { fence.SetEventOnCompletion(value, Default::default()) }.unwrap();
    }

    /// Kept calls reach the queue at `let_go`, in the order they were given, and none before.
    #[test]
    fn kept_calls_go_in_order_and_only_then() {
        let Some((device, queue)) = on_warp() else { return };
        // SAFETY: a new fence each.
        let fence = || unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let (progress, gate) = (fence(), fence());
        queue.signal(&progress, 1).unwrap();
        reached(&progress, 1);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let note = |n: u32| {
            let seen = seen.clone();
            move || seen.lock().unwrap().push(n)
        };
        queue.then(note(0));
        assert_eq!(*seen.lock().unwrap(), [0]);

        queue.hold();
        queue.signal(&progress, 2).unwrap();
        queue.then(note(1));
        queue.wait(&gate, 1).unwrap();
        queue.signal(&progress, 3).unwrap();
        queue.then(note(2));
        std::thread::sleep(std::time::Duration::from_millis(20));
        // SAFETY: plain queries.
        let at = || unsafe { progress.GetCompletedValue() };
        assert_eq!((at(), seen.lock().unwrap().len()), (1, 1));

        assert_eq!(queue.let_go(), 5);
        assert_eq!(*seen.lock().unwrap(), [0, 1, 2]);
        reached(&progress, 2);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(at(), 2, "the wait was handed over behind the signal it was given before");
        // SAFETY: our fence.
        unsafe { gate.Signal(1) }.unwrap();
        reached(&progress, 3);
        // As they come again.
        queue.signal(&progress, 4).unwrap();
        reached(&progress, 4);
    }

    /// What one thread gives while another hands over keeps its order, and nothing is left behind.
    #[test]
    fn calls_given_during_the_hand_over_go_behind() {
        let Some((device, queue)) = on_warp() else { return };
        // SAFETY: a new fence.
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let queue = &queue;
        let order = Arc::new(Mutex::new(Vec::new()));
        for round in 0..200u64 {
            queue.hold();
            std::thread::scope(|s| {
                s.spawn(|| queue.let_go());
                for i in 0..20u64 {
                    let value = round * 20 + i + 1;
                    queue.signal(&fence, value).unwrap();
                    let order = order.clone();
                    queue.then(move || order.lock().unwrap().push(value));
                }
            });
        }
        reached(&fence, 4000);
        assert_eq!(*order.lock().unwrap(), (1..=4000).collect::<Vec<u64>>());
    }
}
