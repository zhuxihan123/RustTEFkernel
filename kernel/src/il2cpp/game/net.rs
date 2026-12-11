//! Mod packets travel from a client to the server. No sockets are opened here.
use super::*;
const MAGIC: &[u8] = b"Terraria With TEFKernel";
const MAX_NAME: usize = 127;
const MAX_DATA: usize = 8192;
const MAX_BODY: usize = 10 + MAGIC.len() + 2 * MAX_NAME + MAX_DATA;
type Receiver = unsafe extern "C" fn(Name, Name, *const u8, i32, i32);
thread_local! {
    static RECEIVER:std::cell::Cell<Option<Receiver>>=const{std::cell::Cell::new(None)};
}
extern "C" fn terraria_net_set_mod_message_handler(cb: Option<Receiver>) {
    RECEIVER.set(cb)
}
pub(super) fn reset() {
    RECEIVER.set(None)
}

fn valid_name(name: &[u8]) -> bool {
    (1..=MAX_NAME).contains(&name.len()) && !name.contains(&0)
}

// MessageBuffer receives the body without the transport's u16 length.
// Names live on the stack until the synchronous Loader callback returns.
fn read_name(input: &mut &[u8]) -> Option<[u8; MAX_NAME + 1]> {
    let len = u16::from_le_bytes(input.split_off(..2)?.try_into().ok()?) as usize;
    let name = input.split_off(..len)?;
    if !valid_name(name) {
        return None;
    }
    let mut terminated = [0; MAX_NAME + 1];
    terminated[..len].copy_from_slice(name);
    Some(terminated)
}
fn deliver(mut data: &[u8], player: i32) -> Option<()> {
    let owner = read_name(&mut data)?;
    let channel = read_name(&mut data)?;
    let len = u32::from_le_bytes(data.split_off(..4)?.try_into().ok()?) as usize;
    if len != data.len() || len > MAX_DATA {
        return None;
    }
    let receive = RECEIVER.get()?;
    // SAFETY: The Loader on this thread owns the registered function. All
    // three byte buffers remain valid until it returns, even on unsubscribe.
    unsafe {
        receive(
            owner.as_ptr().cast(),
            channel.as_ptr().cast(),
            data.as_ptr(),
            len as i32,
            player,
        )
    }
    Some(())
}
fn consume(body: &[u8], player: i32) -> bool {
    let Some(data) = body
        .strip_prefix(&[6, MAGIC.len() as u8])
        .and_then(|rest| rest.strip_prefix(MAGIC))
    else {
        return false;
    };
    // A malformed TEF packet cannot be a vanilla type 6 message.
    if body.len() <= MAX_BODY {
        let _ = deliver(data, player);
    }
    true
}

#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicPtr, Ordering};
#[cfg(target_os = "android")]
static ORIGINAL: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
#[cfg(target_os = "android")]
pub(super) fn install() -> bool {
    let m = lookup(ty(c"Terraria", c"MessageBuffer"), c"ProcessData", 3);
    // SAFETY: PE 301763 declares instance void ProcessData(byte[], int, out int).
    // Keep the typed trampoline resident so managed exceptions can propagate
    // through the original call without crossing a libffi frame.
    unsafe {
        method::patchlib_method_is_instance(m)
            && method::patchlib_method_get_return_type(m) == 0
            && hooks::typed(m, process_data as Handle, ORIGINAL.as_ptr())
    }
}
#[cfg(target_os = "android")]
unsafe extern "C-unwind" fn process_data(buffer: Handle, bytes: Handle, len: i32, kind: *mut i32) {
    if (2..=MAX_BODY as i32).contains(&len)
        && RECEIVER.get().is_some()
        && element::<u8>(bytes, 0) == Some(6)
        && main_field::<i32>(c"netMode") == 2
        && receive_message(buffer, bytes, len as usize)
    {
        if !kind.is_null() {
            // SAFETY: The game supplied one writable out int.
            unsafe { kind.write(6) }
        }
        return;
    }
    // SAFETY: Published by ShadowHook before enabling this detour. Forward
    // the original arguments unmodified, including the game's out parameter.
    unsafe {
        let original = std::mem::transmute::<
            Handle,
            unsafe extern "C-unwind" fn(Handle, Handle, i32, *mut i32),
        >(ORIGINAL.load(Ordering::Acquire));
        original(buffer, bytes, len, kind);
    }
}
#[cfg(target_os = "android")]
#[inline(never)]
fn receive_message(buffer: Handle, bytes: Handle, len: usize) -> bool {
    let mut body = [0u8; MAX_BODY];
    // SAFETY: process_data checked len, byte element width and callback
    // thread. The array API checks the source length before copying.
    if !unsafe { patchlib_array_copy_to_c(body.as_mut_ptr().cast(), bytes, len) } {
        return false;
    }
    consume(
        &body[..len],
        read(class(buffer), buffer, c"whoAmI").unwrap_or(-1),
    )
}

fn message(owner: &[u8], channel: &[u8], bytes: &[u8]) -> Option<Vec<u8>> {
    if !valid_name(owner) || !valid_name(channel) {
        return None;
    }
    let bytes = &bytes[..bytes.len().min(MAX_DATA)];
    let size = u16::try_from(12 + MAGIC.len() + owner.len() + channel.len() + bytes.len()).ok()?;
    let mut out = Vec::with_capacity(size as usize);
    out.extend(size.to_le_bytes());
    out.extend([6, MAGIC.len() as u8]);
    out.extend(MAGIC);
    for name in [owner, channel] {
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(name)
    }
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
    Some(out)
}
unsafe extern "C" fn terraria_net_send_mod_message(
    owner: Name,
    channel: Name,
    data: *const u8,
    len: i32,
) {
    if owner.is_null()
        || channel.is_null()
        || data.is_null() && len > 0
        || main_field::<i32>(c"netMode") != 1
    {
        return;
    }
    let conn = read(ty(c"Terraria", c"Netplay"), null_mut(), c"Connection").unwrap_or_default();
    let client = read(class(conn), conn, c"Client").unwrap_or_default();
    if class(client).is_null() {
        return;
    }
    // SAFETY: Loader lends two names and len payload bytes. Copy into a managed
    // System.Byte[] before calling the attached game's existing client.
    unsafe {
        let bytes = if len <= 0 {
            &[]
        } else {
            std::slice::from_raw_parts(data, len.min(MAX_DATA as i32) as usize)
        };
        let Some(buf) = message(
            CStr::from_ptr(owner).to_bytes(),
            CStr::from_ptr(channel).to_bytes(),
            bytes,
        ) else {
            return;
        };
        let mut arr = patchlib_array_create(buf.len(), ty(c"System", c"Byte"));
        if patchlib_array_copy_from_c(arr, buf.as_ptr().cast(), buf.len()) {
            invoke(
                class(client),
                client,
                c"Send",
                &[slot(&mut arr), slot(&mut (buf.len() as i32))],
                null_mut(),
            );
        }
    }
}
fn send(mut msg: i32, mut n: i32, mut a: f32, mut b: f32, mut c: f32) {
    if main_field::<i32>(c"netMode") == 0 {
        return;
    }
    invoke(
        ty(c"Terraria", c"NetMessage"),
        null_mut(),
        c"SendData",
        &[
            slot(&mut msg),
            slot(&mut -1i32),
            slot(&mut -1i32),
            slot(&mut null_mut::<c_void>()),
            slot(&mut n),
            slot(&mut a),
            slot(&mut b),
            slot(&mut c),
            slot(&mut 0i32),
            slot(&mut 0i32),
            slot(&mut 0i32),
        ],
        null_mut(),
    );
}
extern "C" fn terraria_net_send_tile_action(x: i32, y: i32, action: i32) {
    if x >= 0 && y >= 0 {
        send(17, action, x as f32, y as f32, 0.)
    }
}
extern "C" fn terraria_net_send_tile_square(x: i32, y: i32, w: i32, h: i32) {
    if w > 0 && h > 0 {
        send(20, x, y as f32, w as f32, h as f32)
    }
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_net_set_mod_message_handler,
        terraria_net_send_mod_message,
        terraria_net_send_tile_action,
        terraria_net_send_tile_square
    );
    None
}
#[test]
fn message_lengths() {
    let buf = message(b"owner", b"data", &[42; 9000]).unwrap();
    assert_eq!(u16::from_le_bytes([buf[0], buf[1]]) as usize, buf.len());
    assert_eq!(buf.len(), 12 + MAGIC.len() + 9 + 8192);
    assert!(message(&[1; 65536], b"c", &[]).is_none());
}

#[test]
fn local_message_dispatch_and_truncation() {
    type Packet = (CString, CString, Vec<u8>, i32);
    thread_local! {static SEEN:RefCell<Vec<Packet>>=const{RefCell::new(Vec::new())};}
    unsafe extern "C" fn record(
        owner: Name,
        channel: Name,
        data: *const u8,
        len: i32,
        player: i32,
    ) {
        // SAFETY: deliver supplies two terminated names and len bytes during this call.
        let packet = unsafe {
            (
                CStr::from_ptr(owner).to_owned(),
                CStr::from_ptr(channel).to_owned(),
                std::slice::from_raw_parts(data, len as usize).to_vec(),
                player,
            )
        };
        SEEN.with_borrow_mut(|v| v.push(packet));
    }
    terraria_net_set_mod_message_handler(Some(record));
    let buf = message(b"test", b"abc", b"1\0x").unwrap();
    let body = &buf[2..];
    assert!(!consume(&[6, 0], 7));
    for cut in 0..body.len() {
        consume(&body[..cut], 7);
    }
    let mut corrupt = body.to_vec();
    corrupt[2 + MAGIC.len()] = 128;
    assert!(consume(&corrupt, 7));
    assert!(consume(body, 7));
    reset();
    assert!(consume(body, 7));
    SEEN.with_borrow(|v| {
        assert_eq!(
            v.as_slice(),
            [(c"test".to_owned(), c"abc".to_owned(), b"1\0x".to_vec(), 7)]
        )
    });
}
