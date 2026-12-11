//! Legacy ordered map. Keys are ordered by their bytes, including numbers.

use std::ffi::{c_int, c_void};
use std::ptr;

const LEVELS: usize = 16;
type Path = [*mut Node; LEVELS];

#[repr(C)]
struct Node {
    key: *mut c_void,
    value: *mut c_void,
    forward: *mut *mut Node,
}

#[repr(C)]
#[derive(Default)]
pub(super) struct SkipMap {
    header: *mut Node,
    size: usize,
    key_size: usize,
    value_size: usize,
    level: c_int,
}

#[repr(C)]
#[derive(Default)]
pub(super) struct Iter {
    map: *mut SkipMap,
    current: *mut Node,
    end_key: *mut c_void,
    inclusive: bool,
}

// The Android libc crate doesn't declare the NDK's rand().
unsafe extern "C" {
    fn rand() -> c_int;
}

fn random_level() -> usize {
    let mut level = 1;
    // SAFETY: rand takes no arguments. The SDK promotes with probability 1/4.
    while level < LEVELS && unsafe { rand() } <= libc::RAND_MAX / 4 {
        level += 1;
    }
    level
}

impl Node {
    fn allocate(level: usize, key_size: usize, value_size: usize) -> *mut Node {
        // SAFETY: Levels are bounded by LEVELS. The sentinel owns no data.
        // Initialize all pointers before testing for partial allocation failure.
        unsafe {
            let node = libc::malloc(size_of::<Node>()).cast::<Node>();
            if node.is_null() {
                return node;
            }
            let buffer = |size| {
                if size == 0 {
                    ptr::null_mut()
                } else {
                    libc::malloc(size)
                }
            };
            node.write(Node {
                key: buffer(key_size),
                value: buffer(value_size),
                forward: libc::calloc(level, size_of::<*mut Node>()).cast(),
            });
            if (*node).forward.is_null()
                || (key_size != 0 && (*node).key.is_null())
                || (value_size != 0 && (*node).value.is_null())
            {
                Self::release(node);
                return ptr::null_mut();
            }
            node
        }
    }

    unsafe fn release(node: *mut Self) {
        // SAFETY: An unlinked node uniquely owns its three C buffers.
        unsafe {
            libc::free((*node).key);
            libc::free((*node).value);
            libc::free((*node).forward.cast());
            libc::free(node.cast());
        }
    }
}

impl SkipMap {
    // Optionally retain the predecessors for writes. A null key seeks the
    // largest key. No path is constructed for ordinary lookups.
    unsafe fn predecessor(&self, key: *const c_void, mut path: Option<&mut Path>) -> *mut Node {
        let mut node = self.header;
        // SAFETY: A link at level i always leads to a node with at least
        // i + 1 links. The caller lends key_size bytes when key is non-null.
        unsafe {
            for i in (0..self.level as usize).rev() {
                loop {
                    let next = *(*node).forward.add(i);
                    if next.is_null()
                        || (!key.is_null() && libc::memcmp((*next).key, key, self.key_size) >= 0)
                    {
                        break;
                    }
                    node = next;
                }
                if let Some(path) = &mut path {
                    path[i] = node;
                }
            }
        }
        node
    }

    unsafe fn find(&self, key: *const c_void, path: Option<&mut Path>) -> *mut Node {
        // SAFETY: A live map has a sentinel, and every node has a level 0.
        // The caller lends a non-null key through both comparisons.
        unsafe {
            let prev = self.predecessor(key, path);
            let next = *(*prev).forward;
            if !next.is_null() && libc::memcmp((*next).key, key, self.key_size) == 0 {
                next
            } else {
                ptr::null_mut()
            }
        }
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_init(
    map: *mut SkipMap,
    key_size: usize,
    value_size: usize,
) -> bool {
    if map.is_null()
        || key_size == 0
        || value_size == 0
        || key_size.max(value_size) > isize::MAX as usize
    {
        return false;
    }
    let header = Node::allocate(LEVELS, 0, 0);
    // SAFETY: The caller provides aligned, possibly uninitialized storage.
    unsafe {
        map.write(SkipMap {
            header,
            size: 0,
            key_size,
            value_size,
            level: 1,
        })
    };
    !header.is_null()
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_free(map: *mut SkipMap) {
    // SAFETY: With all iterators released, level zero visits every owned
    // node exactly once. Save the next pointer before freeing the node.
    unsafe {
        let Some(map) = map.as_mut() else { return };
        let mut node = map.header;
        while !node.is_null() {
            let next = *(*node).forward;
            Node::release(node);
            node = next;
        }
        *map = SkipMap::default();
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_put(
    map: *mut SkipMap,
    key: *const c_void,
    value: *const c_void,
) -> bool {
    // SAFETY: Exclusive map access and fully sized inputs are lent by the
    // caller. The sentinel covers any new levels before the node is linked.
    unsafe {
        let Some(map) = map.as_mut() else {
            return false;
        };
        if map.header.is_null() || key.is_null() || value.is_null() {
            return false;
        }
        let mut path = [map.header; LEVELS];
        let existing = map.find(key, Some(&mut path));
        if !existing.is_null() {
            libc::memmove((*existing).value, value, map.value_size);
            return true;
        }
        let level = random_level();
        let node = Node::allocate(level, map.key_size, map.value_size);
        if node.is_null() {
            return false;
        }
        libc::memcpy((*node).key, key, map.key_size);
        libc::memcpy((*node).value, value, map.value_size);
        for (i, &prev) in path[..level].iter().enumerate() {
            let link = (*prev).forward.add(i);
            *(*node).forward.add(i) = *link;
            *link = node;
        }
        map.level = map.level.max(level as c_int);
        map.size += 1;
    }
    true
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_get(
    map: *mut SkipMap,
    key: *const c_void,
) -> *mut c_void {
    // SAFETY: The caller lends a readable map and key, retaining ownership
    // of the returned buffer until the node is removed or the map is freed.
    unsafe {
        let Some(map) = map.as_ref() else {
            return ptr::null_mut();
        };
        if map.header.is_null() || key.is_null() {
            return ptr::null_mut();
        }
        map.find(key, None)
            .as_ref()
            .map_or(ptr::null_mut(), |node| node.value)
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_del(map: *mut SkipMap, key: *const c_void) -> bool {
    // SAFETY: The caller lends a writable map and readable key. Follow only
    // the levels linking to this node, unlink all of them, then free it once.
    unsafe {
        let Some(map) = map.as_mut() else {
            return false;
        };
        if map.header.is_null() || key.is_null() {
            return false;
        }
        let mut path = [map.header; LEVELS];
        let node = map.find(key, Some(&mut path));
        if node.is_null() {
            return false;
        }
        for (i, &prev) in path[..map.level as usize].iter().enumerate() {
            let link = (*prev).forward.add(i);
            if *link != node {
                break;
            }
            *link = *(*node).forward.add(i);
        }
        while map.level > 1 && (*(*map.header).forward.add(map.level as usize - 1)).is_null() {
            map.level -= 1;
        }
        Node::release(node);
        map.size -= 1;
    }
    true
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_min(map: *mut SkipMap) -> *mut c_void {
    // SAFETY: The caller keeps the map alive. The minimum is the sentinel's
    // first level-zero successor, whose value is borrowed from the map.
    unsafe {
        let Some(header) = map.as_ref().and_then(|m| m.header.as_ref()) else {
            return ptr::null_mut();
        };
        (*header.forward)
            .as_ref()
            .map_or(ptr::null_mut(), |node| node.value)
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_max(map: *mut SkipMap) -> *mut c_void {
    // SAFETY: The caller keeps the map live for traversal and use of its
    // borrowed value. An empty map ends at the sentinel, whose value is null.
    unsafe {
        let Some(map) = map.as_ref() else {
            return ptr::null_mut();
        };
        if map.header.is_null() {
            return ptr::null_mut();
        }
        (*map.predecessor(ptr::null(), None)).value
    }
}

impl Iter {
    unsafe fn within_bound(&self, end: *const c_void) -> bool {
        if self.current.is_null() || end.is_null() {
            return !self.current.is_null();
        }
        // SAFETY: The iterator borrows a live map. Both keys hold key_size
        // bytes and remain valid through this comparison.
        let cmp = unsafe { libc::memcmp((*self.current).key, end, (*self.map).key_size) };
        cmp < 0 || (cmp == 0 && self.inclusive)
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_range(
    map: *mut SkipMap,
    start: *const c_void,
    end: *const c_void,
    inclusive: bool,
) -> Iter {
    // SAFETY: The caller holds the map unchanged during iteration. Optional
    // keys are borrowed for this call. Copy the upper bound for a live range.
    unsafe {
        let Some(m) = map.as_ref() else {
            return Iter::default();
        };
        if m.header.is_null() {
            return Iter::default();
        }
        let prev = if start.is_null() {
            m.header
        } else {
            m.predecessor(start, None)
        };
        let mut iter = Iter {
            map,
            current: *(*prev).forward,
            inclusive,
            end_key: ptr::null_mut(),
        };
        if !iter.within_bound(end) {
            iter.current = ptr::null_mut();
        } else if !end.is_null() {
            iter.end_key = libc::malloc(m.key_size);
            if iter.end_key.is_null() {
                return Iter::default();
            }
            libc::memcpy(iter.end_key, end, m.key_size);
        }
        iter
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_skipmap_next(
    iter: *mut Iter,
    key_out: *mut c_void,
    value_out: *mut c_void,
) -> bool {
    // SAFETY: The iterator uniquely owns its copied bound, borrows a live
    // immutable map and may write one key and value to caller-provided buffers.
    unsafe {
        let Some(iter) = iter.as_mut() else {
            return false;
        };
        let Some(map) = iter.map.as_ref() else {
            return false;
        };
        let Some(node) = iter.current.as_ref() else {
            return false;
        };
        if !key_out.is_null() {
            libc::memmove(key_out, node.key, map.key_size);
        }
        if !value_out.is_null() {
            libc::memmove(value_out, node.value, map.value_size);
        }
        iter.current = *node.forward;
        // Legacy next reports whether another entry remains *after* copying.
        if !iter.within_bound(iter.end_key) {
            libc::free(iter.end_key);
            iter.end_key = ptr::null_mut();
            iter.current = ptr::null_mut();
            return false;
        }
    }
    true
}
