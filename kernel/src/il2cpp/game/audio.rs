//! Android AAudio is loaded lazily so API 24/25 can still start without
//! audio. Voices borrow the Loader's interleaved PCM until unregister.
use super::*;
use std::sync::Mutex;
#[repr(C)]
struct Source {
    name: Name,
    rate: i32,
    channels: i32,
    format: i32,
    data: *const u8,
    frames: u64,
    looping: bool,
    volume: f32,
}
struct Voice {
    source: usize,
    pos: f64,
    volume: f32,
    pitch: f32,
    paused: bool,
}
struct Mixer {
    sources: Vec<usize>,
    voices: [Option<Voice>; 48],
    master: f32,
}
static MIX: Mutex<Mixer> = Mutex::new(Mixer {
    sources: Vec::new(),
    voices: [const { None }; 48],
    master: 1.,
});
impl Source {
    fn valid(&self) -> bool {
        let bytes = match self.format {
            1 => 1,
            2 => 2,
            3 => 3,
            4 | 5 => 4,
            _ => return false,
        };
        self.rate > 0
            && self.channels > 0
            && self.frames > 0
            && !self.data.is_null()
            && self.frames <= isize::MAX as u64 / bytes / self.channels as u64
    }
    fn sample(&self, frame: usize, c: usize) -> f32 {
        let i = frame * self.channels as usize + c.min(self.channels as usize - 1);
        // SAFETY: Register checked the byte count. The caller holds the mixer
        // lock and the Loader keeps PCM live until synchronized unregister.
        unsafe {
            match self.format {
                1 => (*self.data.add(i) as f32 - 128.) / 128.,
                2 => self.data.cast::<i16>().add(i).read_unaligned() as f32 / 32768.,
                3 => {
                    let p = self.data.add(i * 3);
                    i32::from_le_bytes([0, *p, *p.add(1), *p.add(2)]) as f32 / 2147483648.
                }
                4 => self.data.cast::<i32>().add(i).read_unaligned() as f32 / 2147483648.,
                _ => self.data.cast::<f32>().add(i).read_unaligned(),
            }
        }
    }
}
impl Mixer {
    fn stop(&mut self, h: usize) {
        for v in &mut self.voices {
            if v.as_ref().is_some_and(|v| v.source == h) {
                *v = None
            }
        }
    }
    fn render(&mut self, out: &mut [f32]) {
        for current in &mut self.voices {
            let Some(v) = current else { continue };
            if v.paused {
                continue;
            }
            // SAFETY: A voice is added only for a registered source. Unregister
            // removes every voice under this same lock before releasing PCM.
            let s = unsafe { &*(v.source as *const Source) };
            let step = s.rate as f64 * v.pitch as f64 / 48000.;
            for frame in out.as_chunks_mut::<2>().0 {
                if v.pos >= s.frames as f64 {
                    if !s.looping {
                        break;
                    }
                    v.pos %= s.frames as f64;
                }
                for (c, sample) in frame.iter_mut().enumerate() {
                    *sample += s.sample(v.pos as usize, c) * v.volume * self.master
                }
                v.pos += step;
            }
            if !s.looping && v.pos >= s.frames as f64 {
                *current = None
            }
        }
        for p in out {
            *p = p.clamp(-1., 1.)
        }
    }
}
pub(super) fn reset() {
    if let Ok(mut m) = MIX.lock() {
        m.sources.clear();
        m.voices.fill_with(|| None);
        m.master = 1.
    }
}
#[cfg(target_os = "android")]
mod device {
    use super::*;
    use libloading::Library;
    type Callback = unsafe extern "C" fn(Handle, Handle, *mut f32, i32) -> i32;
    unsafe extern "C" fn audio(_: Handle, _: Handle, data: *mut f32, n: i32) -> i32 {
        if n <= 0 || data.is_null() {
            return 0;
        }
        // SAFETY: Builder explicitly selects interleaved stereo float output.
        let out = unsafe { std::slice::from_raw_parts_mut(data, n as usize * 2) };
        out.fill(0.);
        if let Ok(mut m) = MIX.try_lock() {
            m.render(out)
        }
        0
    }
    struct Stream {
        _lib: Library,
        _handle: usize,
    }
    static STREAM: OnceLock<Option<Stream>> = OnceLock::new();
    pub(super) fn start() -> bool {
        STREAM.get_or_init(open).is_some()
    }
    fn open() -> Option<Stream> {
        // SAFETY: Match the NDK AAudio.h declarations. Resolve all functions
        // before allocation. The successful stream and library live to exit.
        unsafe {
            let lib = Library::new("libaaudio.so").ok()?;
            macro_rules! get {
                ($name:literal,$f:ty) => {
                    *lib.get::<$f>($name).ok()?
                };
            }
            type Set = unsafe extern "C" fn(Handle, i32);
            type Op = unsafe extern "C" fn(Handle) -> i32;
            let create = get!(
                b"AAudio_createStreamBuilder",
                unsafe extern "C" fn(*mut Handle) -> i32
            );
            let format = get!(b"AAudioStreamBuilder_setFormat", Set);
            let channels = get!(b"AAudioStreamBuilder_setChannelCount", Set);
            let rate = get!(b"AAudioStreamBuilder_setSampleRate", Set);
            let callback = get!(
                b"AAudioStreamBuilder_setDataCallback",
                unsafe extern "C" fn(Handle, Callback, Handle)
            );
            let open = get!(
                b"AAudioStreamBuilder_openStream",
                unsafe extern "C" fn(Handle, *mut Handle) -> i32
            );
            let delete = get!(b"AAudioStreamBuilder_delete", Op);
            let play = get!(b"AAudioStream_requestStart", Op);
            let close = get!(b"AAudioStream_close", Op);
            let mut builder = null_mut();
            let mut stream = null_mut();
            if create(&mut builder) != 0 {
                return None;
            }
            format(builder, 2);
            channels(builder, 2);
            rate(builder, 48000);
            callback(builder, audio, null_mut());
            let result = open(builder, &mut stream);
            delete(builder);
            if result != 0 {
                return None;
            }
            if play(stream) != 0 {
                close(stream);
                return None;
            }
            Some(Stream {
                _lib: lib,
                _handle: stream as usize,
            })
        }
    }
}

unsafe extern "C" fn terraria_audio_manager_register(h: *const Source) -> bool {
    // SAFETY: The SDK lends the source and its immutable PCM up to unregister.
    if !unsafe { h.as_ref() }.is_some_and(Source::valid) {
        return false;
    }
    let Ok(mut m) = MIX.lock() else { return false };
    if !m.sources.contains(&(h as usize)) {
        m.sources.push(h as usize)
    }
    true
}
extern "C" fn terraria_audio_manager_unregister(h: *const Source) -> bool {
    let Ok(mut m) = MIX.lock() else { return false };
    m.stop(h as usize);
    remove(&mut m.sources, |&p| p == h as usize)
}
extern "C" fn terraria_audio_manager_play(h: *const Source, volume: f32, pitch: f32) -> i32 {
    if h.is_null() || !volume.is_finite() || !pitch.is_finite() {
        return -1;
    }
    #[cfg(target_os = "android")]
    if !device::start() {
        return -1;
    }
    let Ok(mut m) = MIX.lock() else { return -1 };
    if !m.sources.contains(&(h as usize)) {
        return -1;
    }
    let Some(i) = m.voices.iter().position(Option::is_none) else {
        return -1;
    };
    // SAFETY: Source is still registered under this guard.
    let default = unsafe { (*h).volume };
    let volume = if volume >= 0. {
        volume
    } else if default > 0. {
        default
    } else {
        1.
    };
    m.voices[i] = Some(Voice {
        source: h as usize,
        pos: 0.,
        volume,
        pitch: if pitch > 0. { pitch } else { 1. },
        paused: false,
    });
    i as i32
}
extern "C" fn terraria_audio_manager_play_at(
    h: *const Source,
    mut volume: f32,
    pitch: f32,
    x: f32,
    y: f32,
) -> i32 {
    if x >= 0.
        && y >= 0.
        && let Some([sx, sy]) = read::<[f32; 2]>(main_class(), null_mut(), c"screenPosition")
    {
        let dx = x - sx - main_field::<i32>(c"screenWidth") as f32 * 0.5;
        let dy = y - sy - main_field::<i32>(c"screenHeight") as f32 * 0.5;
        let dist = dx.hypot(dy);
        if dist >= 2500. {
            return -1;
        }
        volume *= 1. - dist / 2500.;
    }
    terraria_audio_manager_play(h, volume, pitch)
}
fn voice(i: i32, f: impl FnOnce(&mut Voice)) -> bool {
    if let Ok(mut m) = MIX.lock()
        && let Some(Some(v)) = m.voices.get_mut(i as usize)
    {
        f(v);
        true
    } else {
        false
    }
}
extern "C" fn terraria_audio_manager_pause(i: i32) {
    voice(i, |v| v.paused = true);
}
extern "C" fn terraria_audio_manager_resume(i: i32) {
    voice(i, |v| v.paused = false);
}
extern "C" fn terraria_audio_manager_is_playing(i: i32) -> bool {
    voice(i, |_| {})
}
extern "C" fn terraria_audio_manager_set_volume(i: i32, v: f32) {
    voice(i, |s| s.volume = v.max(0.));
}
extern "C" fn terraria_audio_manager_stop(i: i32) {
    if let Ok(mut m) = MIX.lock()
        && let Some(v) = m.voices.get_mut(i as usize)
    {
        *v = None
    }
}
extern "C" fn terraria_audio_manager_stop_all(h: *const Source) {
    if let Ok(mut m) = MIX.lock() {
        m.stop(h as usize)
    }
}
extern "C" fn terraria_audio_manager_set_master_volume(v: f32) {
    if let Ok(mut m) = MIX.lock() {
        m.master = v.max(0.)
    }
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_audio_manager_register,
        terraria_audio_manager_unregister,
        terraria_audio_manager_play,
        terraria_audio_manager_play_at,
        terraria_audio_manager_pause,
        terraria_audio_manager_resume,
        terraria_audio_manager_stop,
        terraria_audio_manager_stop_all,
        terraria_audio_manager_set_volume,
        terraria_audio_manager_is_playing,
        terraria_audio_manager_set_master_volume
    );
    None
}
#[test]
fn pcm_mono_and_unregister() {
    let samples = [16384i16, -16384];
    let source = Source {
        name: c"s".as_ptr(),
        rate: 48000,
        channels: 1,
        format: 2,
        data: samples.as_ptr().cast(),
        frames: 2,
        looping: false,
        volume: 1.,
    };
    let mut m = Mixer {
        sources: Vec::new(),
        voices: [const { None }; 48],
        master: 1.,
    };
    m.voices[0] = Some(Voice {
        source: &raw const source as usize,
        pos: 0.,
        volume: 1.,
        pitch: 1.,
        paused: false,
    });
    let mut out = [0.; 4];
    m.render(&mut out);
    assert_eq!(out, [0.5, 0.5, -0.5, -0.5]);
    assert!(m.voices[0].is_none());
}
