//! DAB+ audio encoder: fdk-aac (with the DAB+ superframe transport of ODR-AudioEnc's copy) and the
//! Reed-Solomon RS(120,110) outer code with virtual interleaving (EN 300 401 / TS 102 563), as
//! odr-audioenc does it. One superframe = 120 ms = five 24 ms CIFs of the sub-channel.

mod rs;

use std::os::raw::{c_int, c_uint, c_void};

pub use rs::rs_120_110;

#[allow(non_camel_case_types)]
type HANDLE_AACENCODER = *mut c_void;

#[repr(C)]
struct BufDesc {
    num_bufs: c_int,
    bufs: *mut *mut c_void,
    buffer_identifiers: *mut c_int,
    buf_sizes: *mut c_int,
    buf_el_sizes: *mut c_int,
}

#[repr(C)]
#[derive(Default)]
struct InArgs {
    num_in_samples: c_int,
    num_anc_bytes: c_int,
}

#[repr(C)]
#[derive(Default)]
struct OutArgs {
    num_out_bytes: c_int,
    num_in_samples: c_int,
    num_anc_bytes: c_int,
    bit_res_state: c_int,
}

#[repr(C)]
struct InfoStruct {
    max_out_buf_bytes: c_uint,
    max_anc_bytes: c_uint,
    in_buf_fill_level: c_uint,
    input_channels: c_uint,
    frame_length: c_uint,
    n_delay: c_uint,
    n_delay_core: c_uint,
    conf_buf: [u8; 64],
    conf_size: c_uint,
}

extern "C" {
    fn aacEncOpen(h: *mut HANDLE_AACENCODER, enc_modules: c_uint, max_channels: c_uint) -> c_int;
    fn aacEncClose(h: *mut HANDLE_AACENCODER) -> c_int;
    fn aacEncoder_SetParam(h: HANDLE_AACENCODER, param: c_int, value: c_uint) -> c_int;
    fn aacEncEncode(h: HANDLE_AACENCODER, inb: *const BufDesc, outb: *const BufDesc, ina: *const InArgs, outa: *mut OutArgs) -> c_int;
    fn aacEncInfo(h: HANDLE_AACENCODER, info: *mut InfoStruct) -> c_int;
}

const AACENC_AOT: c_int = 0x0100;
const AACENC_BITRATE: c_int = 0x0101;
const AACENC_SAMPLERATE: c_int = 0x0103;
const AACENC_GRANULE_LENGTH: c_int = 0x0105;
const AACENC_CHANNELMODE: c_int = 0x0106;
const AACENC_CHANNELORDER: c_int = 0x0107;
const AACENC_AFTERBURNER: c_int = 0x0200;
const AACENC_BANDWIDTH: c_int = 0x0203;
const AACENC_TRANSMUX: c_int = 0x0300;
const TT_DABPLUS: c_uint = 13;
const AOT_DABPLUS_AAC_LC: c_uint = 135;
const AOT_DABPLUS_SBR: c_uint = 136;
const AOT_DABPLUS_PS: c_uint = 137;
const IN_AUDIO_DATA: c_int = 0;
const IN_ANCILLRY_DATA: c_int = 1;
const OUT_BITSTREAM_DATA: c_int = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    AacLc,
    HeAacV1,
    HeAacV2,
}

impl Profile {
    /// As odr-audioenc chooses without an explicit profile.
    pub fn for_bitrate(kbps: u32, channels: u32) -> Profile {
        if channels == 1 {
            if kbps <= 48 {
                Profile::HeAacV1
            } else {
                Profile::AacLc
            }
        } else if kbps <= 48 {
            Profile::HeAacV2
        } else if kbps <= 80 {
            Profile::HeAacV1
        } else {
            Profile::AacLc
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    pub channels: u32,
    pub profile: Profile,
    pub afterburner: bool,
    /// Hz; None: the codec's default
    pub bandwidth: Option<u32>,
}

pub struct Encoder {
    h: HANDLE_AACENCODER,
    /// samples per channel the encoder takes per call (one AU)
    pub frame_length: usize,
    pub channels: usize,
    /// calls per superframe
    pub calls_per_superframe: usize,
    superframe: Vec<u8>,
    bitrate_kbps: u32,
}

unsafe impl Send for Encoder {}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            aacEncClose(&mut self.h);
        }
    }
}

impl Encoder {
    pub fn new(s: &Settings) -> Result<Encoder, String> {
        if s.bitrate_kbps % 8 != 0 || s.bitrate_kbps == 0 || s.bitrate_kbps > 192 {
            return Err(format!("DAB+ bitrate {} kbps: a multiple of 8 up to 192", s.bitrate_kbps));
        }
        if s.sample_rate != 48000 && s.sample_rate != 32000 {
            return Err("DAB+ takes 48 or 32 kHz".into());
        }
        let mut h: HANDLE_AACENCODER = std::ptr::null_mut();
        unsafe {
            if aacEncOpen(&mut h, 0x01 | 0x02 | 0x04, s.channels) != 0 {
                return Err("aacEncOpen failed".into());
            }
            let aot = match s.profile {
                Profile::AacLc => AOT_DABPLUS_AAC_LC,
                Profile::HeAacV1 => AOT_DABPLUS_SBR,
                Profile::HeAacV2 => AOT_DABPLUS_PS,
            };
            let set = |p: c_int, v: c_uint, what: &str| -> Result<(), String> {
                if aacEncoder_SetParam(h, p, v) != 0 {
                    Err(format!("fdk-aac: cannot set {what} = {v}"))
                } else {
                    Ok(())
                }
            };
            let r = (|| {
                set(AACENC_AOT, aot, "profile")?;
                set(AACENC_SAMPLERATE, s.sample_rate, "sample rate")?;
                set(AACENC_CHANNELMODE, s.channels, "channels")?;
                set(AACENC_CHANNELORDER, 1, "channel order")?;
                set(AACENC_GRANULE_LENGTH, 960, "granule length")?;
                set(AACENC_TRANSMUX, TT_DABPLUS, "transport")?;
                set(AACENC_BITRATE, s.bitrate_kbps * 1000, "bitrate")?;
                set(AACENC_AFTERBURNER, u32::from(s.afterburner), "afterburner")?;
                if let Some(bw) = s.bandwidth {
                    set(AACENC_BANDWIDTH, bw, "bandwidth")?;
                }
                Ok(())
            })();
            if let Err(e) = r {
                aacEncClose(&mut h);
                return Err(e);
            }
            if aacEncEncode(h, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()) != 0 {
                aacEncClose(&mut h);
                return Err("fdk-aac: initialisation failed (profile / bitrate / sample rate do not fit)".into());
            }
            let mut info: InfoStruct = std::mem::zeroed();
            aacEncInfo(h, &mut info);
            let calls = if s.profile == Profile::AacLc { s.sample_rate / 8000 } else { s.sample_rate / 16000 };
            Ok(Encoder {
                h,
                frame_length: info.frame_length as usize,
                channels: s.channels as usize,
                calls_per_superframe: calls as usize,
                superframe: vec![0u8; s.bitrate_kbps as usize / 8 * 120],
                bitrate_kbps: s.bitrate_kbps,
            })
        }
    }

    /// Bytes of one 24 ms CIF of the sub-channel.
    pub fn frame_bytes(&self) -> usize {
        self.bitrate_kbps as usize * 3
    }

    /// Encode one AU worth of interleaved 16-bit samples (`frame_length * channels`) with its PAD (the
    /// bytes as they go into the AU: X-PAD reversed, then F-PAD). Returns a complete superframe with RS
    /// parity when one is ready.
    pub fn encode(&mut self, pcm: &[i16], pad: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let mut in_ptrs: [*mut c_void; 2] = [pcm.as_ptr() as *mut c_void, pad.as_ptr() as *mut c_void];
        let mut in_ids = [IN_AUDIO_DATA, IN_ANCILLRY_DATA];
        let mut in_sizes = [(pcm.len() * 2) as c_int, pad.len() as c_int];
        let mut in_el = [2 as c_int, 1];
        let inb = BufDesc {
            num_bufs: if pad.is_empty() { 1 } else { 2 },
            bufs: in_ptrs.as_mut_ptr(),
            buffer_identifiers: in_ids.as_mut_ptr(),
            buf_sizes: in_sizes.as_mut_ptr(),
            buf_el_sizes: in_el.as_mut_ptr(),
        };
        let mut out_ptr: *mut c_void = self.superframe.as_mut_ptr() as *mut c_void;
        let mut out_id = OUT_BITSTREAM_DATA;
        let mut out_size = self.superframe.len() as c_int;
        let mut out_el: c_int = 1;
        let outb = BufDesc { num_bufs: 1, bufs: &mut out_ptr, buffer_identifiers: &mut out_id, buf_sizes: &mut out_size, buf_el_sizes: &mut out_el };
        let ina = InArgs { num_in_samples: pcm.len() as c_int, num_anc_bytes: pad.len() as c_int };
        let mut outa = OutArgs::default();
        let err = unsafe { aacEncEncode(self.h, &inb, &outb, &ina, &mut outa) };
        if err != 0 {
            return Err(format!("fdk-aac: encoding failed ({err:#x})"));
        }
        if outa.num_out_bytes == 0 {
            return Ok(None);
        }
        let mut sf = self.superframe.clone();
        rs_120_110(&mut sf, self.bitrate_kbps as usize / 8);
        self.superframe.fill(0);
        Ok(Some(sf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_superframes() {
        for (kbps, profile, rate) in
            [(96, Profile::HeAacV1, 48000), (48, Profile::HeAacV2, 48000), (128, Profile::AacLc, 48000), (48, Profile::HeAacV2, 32000), (64, Profile::HeAacV1, 32000), (96, Profile::AacLc, 32000)]
        {
            let mut e = Encoder::new(&Settings { bitrate_kbps: kbps, sample_rate: rate, channels: 2, profile, afterburner: true, bandwidth: None }).unwrap();
            let n = e.frame_length * 2;
            let mut out = Vec::new();
            for i in 0..200 {
                let pcm: Vec<i16> = (0..n).map(|k| ((((i * n + k) as f32) * 0.05).sin() * 8000.0) as i16).collect();
                if let Some(sf) = e.encode(&pcm, &[0x00, 0x00]).unwrap() {
                    out.push(sf);
                }
            }
            assert!(out.len() > 5, "{kbps}: {} superframes", out.len());
            assert!(out.iter().all(|s| s.len() == kbps as usize / 8 * 120));
        }
    }
}
