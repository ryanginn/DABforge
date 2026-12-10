//! DAB audio (MPEG-1 Layer II, "MP2"): toolame-dab, the encoder of ODR-AudioEnc, built in. It puts
//! the PAD and the ScF-CRC where DAB wants them (EN 300 401 clause 7.4). Its state is global, so
//! every encoder runs in a process of its own: DABforge's own program started with `mp2-encode`
//! (see `child_main`), fed with sound and PAD over a pipe, one frame at a time.

use std::io::{Read, Write};
use std::os::raw::{c_char, c_int, c_long, c_short, c_uchar};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// Stereo samples in one frame (24 ms at 48 kHz).
pub const FRAME_SAMPLES: usize = 1152;

mod ffi {
    use super::*;
    extern "C" {
        pub fn toolame_init() -> c_int;
        pub fn toolame_set_samplerate(sample_rate: c_long) -> c_int;
        pub fn toolame_set_psy_model(model: c_int) -> c_int;
        pub fn toolame_set_channel_mode(mode: c_char) -> c_int;
        pub fn toolame_set_bitrate(kbps: c_int) -> c_int;
        pub fn toolame_set_pad(pad_len: c_int) -> c_int;
        pub fn toolame_encode_frame(buffer: *mut [c_short; FRAME_SAMPLES], xpad_data: *mut c_uchar, xpad_len: usize, out: *mut c_uchar, out_size: usize) -> c_int;
    }
}

/// The encoder process: `mp2-encode <kbps> <pad bytes> [<psy model 0..3> [<mode s|j|d|m>]]`. Reads requests from stdin (the number of
/// PAD bytes used, the PAD buffer of `pad bytes`, the samples of a frame as interleaved stereo i16
/// little-endian) and answers each with the length (u32 little-endian) and the MP2 bytes that came
/// out. Ends when stdin does.
pub fn child_main(args: &[String]) -> i32 {
    let (Some(kbps), Some(pad_len)) = (args.first().and_then(|a| a.parse::<c_int>().ok()), args.get(1).and_then(|a| a.parse::<usize>().ok())) else {
        eprintln!("usage: mp2-encode <kbps> <pad bytes> [<psy model 0..3> [<mode s|j|d|m>]]");
        return 2;
    };
    // as odr-audioenc: psychoacoustic model 1, joint stereo
    let psy = args.get(2).and_then(|a| a.parse::<c_int>().ok()).unwrap_or(1);
    let mode = args.get(3).and_then(|a| a.chars().next()).filter(|c| "sjdm".contains(*c)).unwrap_or('j');
    // SAFETY: the library is used by this one thread of this process alone, as it must be
    let err = unsafe {
        let mut e = ffi::toolame_init();
        if e == 0 {
            e = ffi::toolame_set_samplerate(48_000);
        }
        if e == 0 {
            e = ffi::toolame_set_psy_model(psy);
        }
        if e == 0 {
            e = ffi::toolame_set_channel_mode(mode as u8 as c_char);
        }
        // the length of the ScF-CRC depends on the rate and the mode set before
        if e == 0 {
            e = ffi::toolame_set_bitrate(kbps);
        }
        if e == 0 {
            e = ffi::toolame_set_pad(pad_len as c_int);
        }
        e
    };
    if err != 0 {
        eprintln!("mp2-encode: toolame-dab cannot encode {kbps} kbps with {pad_len} PAD bytes, psy model {psy}, mode {mode} ({err})");
        return 1;
    }
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut req = vec![0u8; 1 + pad_len + FRAME_SAMPLES * 4];
    let mut pad = vec![0u8; pad_len.max(2)];
    let mut pcm = [[0 as c_short; FRAME_SAMPLES]; 2];
    let mut out = vec![0u8; 16 * 1024];
    while input.read_exact(&mut req).is_ok() {
        let used = usize::from(req[0]).min(pad_len);
        pad[..pad_len].copy_from_slice(&req[1..1 + pad_len]);
        for (i, s) in req[1 + pad_len..].chunks_exact(4).enumerate() {
            pcm[0][i] = i16::from_le_bytes([s[0], s[1]]);
            pcm[1][i] = i16::from_le_bytes([s[2], s[3]]);
        }
        // mono: the library takes the first channel, made of both
        if mode == 'm' {
            let [left, right] = &mut pcm;
            for (l, r) in left.iter_mut().zip(right.iter()) {
                *l = ((i32::from(*l) + i32::from(*r)) / 2) as c_short;
            }
        }
        // SAFETY: the buffers are as long as the library reads and writes
        let n = unsafe { ffi::toolame_encode_frame(pcm.as_mut_ptr(), pad.as_mut_ptr(), used, out.as_mut_ptr(), out.len()) };
        if n < 0 {
            eprintln!("mp2-encode: the frame could not be encoded ({n})");
            return 1;
        }
        let n = n as usize;
        if output.write_all(&(n as u32).to_le_bytes()).and_then(|()| output.write_all(&out[..n])).and_then(|()| output.flush()).is_err() {
            return 0;
        }
    }
    0
}

/// One DAB (MP2) encoder: 48 kHz, `kbps`, PAD of `pad_len` bytes per frame, the psychoacoustic
/// model and channel mode given (odr-audioenc's --dabpsy and --dabmode).
pub struct Encoder {
    child: Child,
    to: ChildStdin,
    from: ChildStdout,
    pad_len: usize,
    kbps: u32,
    req: Vec<u8>,
}

impl Encoder {
    /// Starts the encoder process: `program` is DABforge's own program (it answers `mp2-encode`).
    pub fn new(program: &std::path::Path, kbps: u32, pad_len: usize, psy: u8, mode: char) -> Result<Self, String> {
        let pad_len = pad_len.min(255);
        let mut child = Command::new(program)
            .args(["mp2-encode", &kbps.to_string(), &pad_len.to_string(), &psy.to_string(), &mode.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("MP2 encoder: {e}"))?;
        let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else { return Err("MP2 encoder: no pipes".into()) };
        Ok(Self { child, to, from, pad_len, kbps, req: Vec::with_capacity(1 + pad_len + FRAME_SAMPLES * 4) })
    }

    /// Bytes of one 24 ms frame of the sub-channel: 3 * kbps.
    pub fn frame_bytes(&self) -> usize {
        self.kbps as usize * 3
    }

    /// One frame of sound (FRAME_SAMPLES stereo samples, interleaved) with its PAD (the bytes that
    /// are used, F-PAD last, as the DAB+ encoder takes them): the MP2 bytes that came out of it.
    pub fn encode(&mut self, pcm: &[i16], pad: &[u8]) -> Result<Vec<u8>, String> {
        let used = pad.len().min(self.pad_len);
        // no X-PAD and an empty F-PAD: nothing to carry
        let used = if used == 2 && pad.iter().all(|&b| b == 0) { 0 } else { used };
        self.req.clear();
        self.req.push(used as u8);
        self.req.resize(1 + self.pad_len - used, 0);
        self.req.extend_from_slice(&pad[pad.len() - used..]);
        for i in 0..FRAME_SAMPLES {
            let l = pcm.get(2 * i).copied().unwrap_or(0);
            let r = pcm.get(2 * i + 1).copied().unwrap_or(0);
            self.req.extend_from_slice(&l.to_le_bytes());
            self.req.extend_from_slice(&r.to_le_bytes());
        }
        self.to.write_all(&self.req).map_err(|e| format!("MP2 encoder: {e}"))?;
        let mut len = [0u8; 4];
        self.from.read_exact(&mut len).map_err(|e| format!("MP2 encoder: {e}"))?;
        let mut out = vec![0u8; u32::from_le_bytes(len) as usize];
        self.from.read_exact(&mut out).map_err(|e| format!("MP2 encoder: {e}"))?;
        Ok(out)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The encoder runs in this process here: the library alone, without the pipe.
    #[test]
    fn frames_have_the_length_of_the_bitrate_and_carry_the_pad() {
        // SAFETY: the only test that touches the library
        unsafe {
            assert_eq!(ffi::toolame_init(), 0);
            assert_eq!(ffi::toolame_set_samplerate(48_000), 0);
            assert_eq!(ffi::toolame_set_psy_model(1), 0);
            assert_eq!(ffi::toolame_set_channel_mode(b'j' as c_char), 0);
            assert_eq!(ffi::toolame_set_bitrate(128), 0);
            assert_eq!(ffi::toolame_set_pad(16), 0);
        }
        let mut pcm = [[0 as c_short; FRAME_SAMPLES]; 2];
        let mut out = vec![0u8; 16 * 1024];
        let mut all = Vec::new();
        for f in 0..100 {
            for i in 0..FRAME_SAMPLES {
                let t = (f * FRAME_SAMPLES + i) as f32 / 48_000.0;
                let v = ((t * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
                pcm[0][i] = v;
                pcm[1][i] = v / 2;
            }
            // F-PAD with the X-PAD indicator of a short X-PAD, four bytes of X-PAD before it
            let mut pad = vec![0u8; 16];
            pad[10..16].copy_from_slice(&[0xA1, 0xA2, 0xA3, 0xA4, 0x10, 0x00]);
            let n = unsafe { ffi::toolame_encode_frame(pcm.as_mut_ptr(), pad.as_mut_ptr(), 6, out.as_mut_ptr(), out.len()) };
            assert!(n >= 0);
            all.extend_from_slice(&out[..n as usize]);
        }
        // 128 kbps at 48 kHz: 384 bytes a frame, each with the sync word of MPEG-1 Layer II; the
        // library hands its output on in lumps of several frames
        assert!(all.len() >= 80 * 384, "{} bytes", all.len());
        for (i, f) in all.chunks_exact(384).enumerate() {
            assert_eq!((f[0], f[1] & 0xFE), (0xFF, 0xFC), "frame {i}");
            // the F-PAD is the last two bytes, the X-PAD before the ScF-CRC
            assert_eq!(&f[382..], &[0x10, 0x00], "frame {i}");
        }
    }
}
