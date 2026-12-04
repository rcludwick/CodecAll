//! Unified codec interface across all modes (port of `src/codec.c` /
//! `include/voc_codec.h`): PCM frames in, bits out ([`Encoder`]); bits in,
//! PCM frames out ([`Decoder`]).
//!
//! Bits are passed one per byte (`0`/`1`), first transmitted bit first.

#[cfg(feature = "hr")]
use crate::ambe2hr::{self, HrState, HR_INVALID, HR_TONE};
use crate::analysis::Analyzer;
use crate::consts::{
    DS_FRAME_BITS, DS_VOICE_BITS, GSM_BITS, GSM_PARAMS, HR_BITS, HR_CH_BITS, IMBE_BITS,
    IMBE_CH_BITS,
};
use crate::dstar::{self, DstarEnc, DstarState};
use crate::gsm610::{self, GsmDec, GsmEnc};
use crate::imbe::{self, ImbeState};
use crate::synthesis::Synth;
#[cfg(feature = "hr")]
use crate::tonedet::ToneDet;
use crate::{Params, FRAME};

/// Frame error threshold for 72-bit frames (`hr72`, `dstar`).
const HR72_MAX_CORRECTED: i32 = 5;

/// IMBE frame repeat thresholds (TIA-102.BABA Section 7.7).
const IMBE_REPEAT_E0: i32 = 2;
const IMBE_REPEAT_ET: i32 = 10;

/// Supported bitstream modes (`voc_mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Unquantised MBE parameters (no bitstream; testing).
    Model,
    /// AMBE+2 half-rate 49-bit voice frame, 2450 bps (requires feature `hr`).
    Hr49,
    /// AMBE+2 half-rate 72-bit channel frame, 3600 bps (requires feature `hr`).
    Hr72,
    /// D-STAR AMBE 72-bit frame, 3600 bps.
    Dstar,
    /// IMBE full-rate 88-bit voice frame, 4400 bps (P25 Phase 1).
    Imbe,
    /// IMBE full-rate 144-bit channel frame, 7200 bps (P25 Phase 1 with FEC).
    Imbe144,
    /// GSM 06.10 full rate, 264-bit RTP frame (EchoLink).
    Gsm,
}

impl Mode {
    /// Look up a mode by its CLI/C name (`voc_mode_by_name`):
    /// `"model"`, `"hr"`, `"hr72"`, `"dstar"`, `"imbe"`, `"imbe144"`, `"gsm"`.
    pub fn by_name(name: &str) -> Option<Mode> {
        match name {
            "model" => Some(Mode::Model),
            "hr" => Some(Mode::Hr49),
            "hr72" => Some(Mode::Hr72),
            "dstar" => Some(Mode::Dstar),
            "imbe" => Some(Mode::Imbe),
            "imbe144" => Some(Mode::Imbe144),
            "gsm" => Some(Mode::Gsm),
            _ => None,
        }
    }

    /// Canonical name of this mode (`voc_mode_name`).
    pub fn name(self) -> &'static str {
        match self {
            Mode::Model => "model",
            Mode::Hr49 => "hr",
            Mode::Hr72 => "hr72",
            Mode::Dstar => "dstar",
            Mode::Imbe => "imbe",
            Mode::Imbe144 => "imbe144",
            Mode::Gsm => "gsm",
        }
    }

    /// Whether this mode is compiled into the crate (false for `Hr49`/`Hr72`
    /// without feature `hr`).
    pub fn is_enabled(self) -> bool {
        match self {
            Mode::Model | Mode::Dstar | Mode::Imbe | Mode::Imbe144 | Mode::Gsm => true,
            Mode::Hr49 | Mode::Hr72 => cfg!(feature = "hr"),
        }
    }

    /// Samples per frame (160).
    pub fn frame_samples(self) -> usize {
        FRAME
    }

    /// Bits per frame (0 for [`Mode::Model`]).
    pub fn frame_bits(self) -> usize {
        match self {
            Mode::Model => 0,
            Mode::Hr49 => HR_BITS,
            Mode::Hr72 => HR_CH_BITS,
            Mode::Dstar => DS_FRAME_BITS,
            Mode::Imbe => IMBE_BITS,
            Mode::Imbe144 => IMBE_CH_BITS,
            Mode::Gsm => GSM_BITS,
        }
    }
}

enum EncInner {
    Model {
        an: Box<Analyzer>,
        last: Box<Params>,
    },
    #[cfg(feature = "hr")]
    Hr {
        an: Box<Analyzer>,
        hr: Box<HrState>,
        td: Box<ToneDet>,
        fec: bool,
    },
    Dstar {
        an: Box<Analyzer>,
        ds: Box<DstarEnc>,
    },
    Imbe {
        an: Box<Analyzer>,
        imbe: Box<ImbeState>,
        fec: bool,
    },
    Gsm {
        gsm: Box<GsmEnc>,
    },
}

/// Unified vocoder encoder (`voc_enc`).
pub struct Encoder {
    mode: Mode,
    inner: EncInner,
}

impl Encoder {
    /// Create an encoder for `mode` (`voc_enc_new`). Returns `None` if the mode
    /// was not compiled in (e.g. `Mode::Hr49`/`Mode::Hr72` without `hr`).
    pub fn new(mode: Mode) -> Option<Self> {
        let inner = match mode {
            Mode::Model => EncInner::Model {
                an: Box::new(Analyzer::new()),
                last: Box::new(Params::default()),
            },
            #[cfg(feature = "hr")]
            Mode::Hr49 => EncInner::Hr {
                an: Box::new(Analyzer::new()),
                hr: Box::new(HrState::new()),
                td: Box::new(ToneDet::new()),
                fec: false,
            },
            #[cfg(feature = "hr")]
            Mode::Hr72 => EncInner::Hr {
                an: Box::new(Analyzer::new()),
                hr: Box::new(HrState::new()),
                td: Box::new(ToneDet::new()),
                fec: true,
            },
            #[cfg(not(feature = "hr"))]
            Mode::Hr49 | Mode::Hr72 => return None,
            Mode::Dstar => EncInner::Dstar {
                an: Box::new(Analyzer::new()),
                ds: Box::new(DstarEnc::new()),
            },
            Mode::Imbe => EncInner::Imbe {
                an: Box::new(Analyzer::new()),
                imbe: Box::new(ImbeState::new()),
                fec: false,
            },
            Mode::Imbe144 => EncInner::Imbe {
                an: Box::new(Analyzer::new()),
                imbe: Box::new(ImbeState::new()),
                fec: true,
            },
            Mode::Gsm => EncInner::Gsm {
                gsm: Box::new(GsmEnc::new()),
            },
        };
        Some(Encoder { mode, inner })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn frame_samples(&self) -> usize {
        self.mode.frame_samples()
    }

    pub fn frame_bits(&self) -> usize {
        self.mode.frame_bits()
    }

    /// Last analyzed model parameters for [`Mode::Model`] pass-through.
    pub fn last_params(&self) -> Option<&Params> {
        match &self.inner {
            EncInner::Model { last, .. } => Some(last),
            _ => None,
        }
    }

    /// Encode one 160-sample PCM frame into `bits` (`voc_encode`).
    /// `bits` must be at least `self.frame_bits()` bytes long.
    pub fn encode(&mut self, pcm: &[i16; FRAME], bits: &mut [u8]) {
        match &mut self.inner {
            EncInner::Model { an, last } => {
                an.analyze(pcm, last);
            }
            #[cfg(feature = "hr")]
            EncInner::Hr { an, hr, td, fec } => {
                let mut p = Params::default();
                an.analyze(pcm, &mut p);
                let v = td
                    .run(pcm)
                    .and_then(|(f1, f2, ta)| ambe2hr::encode_dual(f1, f2, ta))
                    .unwrap_or_else(|| hr.encode(&p));
                if *fec {
                    bits[..HR_CH_BITS].copy_from_slice(&ambe2hr::fec_encode(&v));
                } else {
                    bits[..HR_BITS].copy_from_slice(&v);
                }
            }
            EncInner::Dstar { an, ds } => {
                let mut p = Params::default();
                an.analyze(pcm, &mut p);
                let v = ds.encode(&p);
                bits[..DS_FRAME_BITS].copy_from_slice(&dstar::pack(&v));
            }
            EncInner::Imbe { an, imbe, fec } => {
                let mut p = Params::default();
                an.analyze(pcm, &mut p);
                let u = imbe.encode(&p);
                if *fec {
                    bits[..IMBE_CH_BITS].copy_from_slice(&imbe::fec_encode(&u));
                } else {
                    bits[..IMBE_BITS].copy_from_slice(&u);
                }
            }
            EncInner::Gsm { gsm } => {
                let mut par = [0i16; GSM_PARAMS];
                gsm.encode(pcm, &mut par);
                bits[..GSM_BITS].copy_from_slice(&gsm610::pack(&par));
            }
        }
    }

    /// Parameter-domain encode for transcoding (`voc_encode_params`).
    /// Returns `0` on success, or `-2` if this mode has no MBE parameter layer.
    pub fn encode_params(&mut self, params: &Params, bits: &mut [u8]) -> i32 {
        match &mut self.inner {
            EncInner::Imbe { imbe, fec, .. } => {
                let u = imbe.encode(params);
                if *fec {
                    bits[..IMBE_CH_BITS].copy_from_slice(&imbe::fec_encode(&u));
                } else {
                    bits[..IMBE_BITS].copy_from_slice(&u);
                }
                0
            }
            #[cfg(feature = "hr")]
            EncInner::Hr { hr, fec, .. } => {
                let v = hr.encode(params);
                if *fec {
                    bits[..HR_CH_BITS].copy_from_slice(&ambe2hr::fec_encode(&v));
                } else {
                    bits[..HR_BITS].copy_from_slice(&v);
                }
                0
            }
            _ => -2,
        }
    }
}

enum DecInner {
    Model {
        sy: Box<Synth>,
    },
    #[cfg(feature = "hr")]
    Hr {
        sy: Box<Synth>,
        hr: Box<HrState>,
        fec: bool,
    },
    Dstar {
        sy: Box<Synth>,
        ds: Box<DstarState>,
    },
    Imbe {
        sy: Box<Synth>,
        imbe: Box<ImbeState>,
        fec: bool,
    },
    Gsm {
        gsm: Box<GsmDec>,
    },
}

/// Unified vocoder decoder (`voc_dec`).
pub struct Decoder {
    mode: Mode,
    inner: DecInner,
}

impl Decoder {
    /// Create a decoder for `mode` (`voc_dec_new`). Returns `None` if the mode
    /// was not compiled in.
    pub fn new(mode: Mode) -> Option<Self> {
        let inner = match mode {
            Mode::Model => DecInner::Model {
                sy: Box::new(Synth::new(1)),
            },
            #[cfg(feature = "hr")]
            Mode::Hr49 => DecInner::Hr {
                sy: Box::new(Synth::new(1)),
                hr: Box::new(HrState::new()),
                fec: false,
            },
            #[cfg(feature = "hr")]
            Mode::Hr72 => DecInner::Hr {
                sy: Box::new(Synth::new(1)),
                hr: Box::new(HrState::new()),
                fec: true,
            },
            #[cfg(not(feature = "hr"))]
            Mode::Hr49 | Mode::Hr72 => return None,
            Mode::Dstar => DecInner::Dstar {
                sy: Box::new(Synth::new(1)),
                ds: Box::new(DstarState::new()),
            },
            Mode::Imbe => DecInner::Imbe {
                sy: Box::new(Synth::new(1)),
                imbe: Box::new(ImbeState::new()),
                fec: false,
            },
            Mode::Imbe144 => DecInner::Imbe {
                sy: Box::new(Synth::new(1)),
                imbe: Box::new(ImbeState::new()),
                fec: true,
            },
            Mode::Gsm => DecInner::Gsm {
                gsm: Box::new(GsmDec::new()),
            },
        };
        Some(Decoder { mode, inner })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn frame_samples(&self) -> usize {
        self.mode.frame_samples()
    }

    pub fn frame_bits(&self) -> usize {
        self.mode.frame_bits()
    }

    /// Synthesize unquantised model parameters for [`Mode::Model`] (the safe
    /// equivalent of pairing encoder and decoder with `voc_codec_link`).
    pub fn decode_model(&mut self, params: &Params, pcm: &mut [i16; FRAME]) {
        if let DecInner::Model { sy } = &mut self.inner {
            let mut p = *params;
            if p.l == 0 {
                p.w0 = 0.1;
                p.l = 1;
            }
            sy.synthesize(&p, pcm);
        }
    }

    /// Decode one frame of bits into 160 PCM samples (`voc_decode`).
    /// Returns the number of channel bit errors corrected (`0` for modes
    /// without FEC), or `-1` if the frame was unusable and concealed.
    pub fn decode(&mut self, bits: &[u8], pcm: &mut [i16; FRAME]) -> i32 {
        match &mut self.inner {
            DecInner::Model { sy } => {
                let p = Params {
                    w0: 0.1,
                    l: 1,
                    ..Params::default()
                };
                sy.synthesize(&p, pcm);
                0
            }
            #[cfg(feature = "hr")]
            DecInner::Hr { sy, hr, fec } => {
                let mut p = Params::default();
                let ret = if *fec {
                    let ch: &[u8; HR_CH_BITS] = bits[..HR_CH_BITS].try_into().unwrap();
                    let (v, nerr) = ambe2hr::fec_decode(ch);
                    if !(0..=HR72_MAX_CORRECTED).contains(&nerr) {
                        hr.conceal(&mut p);
                        -1
                    } else if hr.decode(&v, &mut p) == HR_INVALID {
                        -1
                    } else {
                        nerr
                    }
                } else {
                    let v: &[u8; HR_BITS] = bits[..HR_BITS].try_into().unwrap();
                    if hr.decode(v, &mut p) == HR_INVALID {
                        -1
                    } else {
                        0
                    }
                };
                sy.synthesize(&p, pcm);
                ret
            }
            DecInner::Dstar { sy, ds } => {
                let mut p = Params::default();
                let ch: &[u8; DS_FRAME_BITS] = bits[..DS_FRAME_BITS].try_into().unwrap();
                let mut v = [0u8; DS_VOICE_BITS];
                let nerr = dstar::unpack(ch, &mut v);
                let ret = if !(0..=HR72_MAX_CORRECTED).contains(&nerr) {
                    ds.conceal(&mut p);
                    -1
                } else {
                    ds.decode_voice(&v, &mut p);
                    nerr
                };
                sy.synthesize(&p, pcm);
                ret
            }
            DecInner::Imbe { sy, imbe, fec } => {
                let mut p = Params::default();
                let ret = if *fec {
                    let ch: &[u8; IMBE_CH_BITS] = bits[..IMBE_CH_BITS].try_into().unwrap();
                    let (u, et, e0) = imbe::fec_decode(ch);
                    if e0 >= IMBE_REPEAT_E0 && et >= IMBE_REPEAT_ET {
                        imbe.conceal(&mut p);
                        -1
                    } else if imbe.decode(&u, &mut p) < 0 {
                        -1
                    } else {
                        0
                    }
                } else {
                    let u: &[u8; IMBE_BITS] = bits[..IMBE_BITS].try_into().unwrap();
                    imbe.decode(u, &mut p)
                };
                sy.synthesize(&p, pcm);
                ret
            }
            DecInner::Gsm { gsm } => {
                let raw: &[u8; GSM_BITS] = bits[..GSM_BITS].try_into().unwrap();
                let mut par = [0i16; GSM_PARAMS];
                if gsm610::unpack(raw, &mut par) < 0 {
                    gsm.conceal(pcm);
                    -1
                } else {
                    gsm.decode(&par, pcm);
                    0
                }
            }
        }
    }

    /// Frame lost by the transport: conceal (`voc_decode_erasure`).
    pub fn decode_erasure(&mut self, pcm: &mut [i16; FRAME]) {
        match &mut self.inner {
            #[cfg(feature = "hr")]
            DecInner::Hr { sy, hr, .. } => {
                let mut p = Params::default();
                hr.conceal(&mut p);
                sy.synthesize(&p, pcm);
            }
            DecInner::Dstar { sy, ds } => {
                let mut p = Params::default();
                ds.conceal(&mut p);
                sy.synthesize(&p, pcm);
            }
            DecInner::Imbe { sy, imbe, .. } => {
                let mut p = Params::default();
                imbe.conceal(&mut p);
                sy.synthesize(&p, pcm);
            }
            DecInner::Gsm { gsm } => {
                gsm.conceal(pcm);
            }
            DecInner::Model { .. } => {
                pcm.fill(0);
            }
        }
    }

    /// Parameter-domain decode for transcoding (`voc_decode_params`).
    /// Returns `0` voice, `1` tone frame, `-1` concealed, `-2` if this mode has
    /// no MBE parameter layer.
    pub fn decode_params(&mut self, bits: &[u8], params: &mut Params) -> i32 {
        match &mut self.inner {
            DecInner::Imbe { imbe, fec, .. } => {
                if *fec {
                    let ch: &[u8; IMBE_CH_BITS] = bits[..IMBE_CH_BITS].try_into().unwrap();
                    let (u, et, e0) = imbe::fec_decode(ch);
                    if e0 >= IMBE_REPEAT_E0 && et >= IMBE_REPEAT_ET {
                        imbe.conceal(params);
                        -1
                    } else if imbe.decode(&u, params) < 0 {
                        -1
                    } else {
                        0
                    }
                } else {
                    let u: &[u8; IMBE_BITS] = bits[..IMBE_BITS].try_into().unwrap();
                    imbe.decode(u, params)
                }
            }
            #[cfg(feature = "hr")]
            DecInner::Hr { hr, fec, .. } => {
                let r = if *fec {
                    let ch: &[u8; HR_CH_BITS] = bits[..HR_CH_BITS].try_into().unwrap();
                    let (v, nerr) = ambe2hr::fec_decode(ch);
                    if !(0..=HR72_MAX_CORRECTED).contains(&nerr) {
                        hr.conceal(params);
                        return -1;
                    }
                    hr.decode(&v, params)
                } else {
                    let v: &[u8; HR_BITS] = bits[..HR_BITS].try_into().unwrap();
                    hr.decode(v, params)
                };
                if r == HR_TONE {
                    1
                } else if r == HR_INVALID {
                    -1
                } else {
                    0
                }
            }
            _ => -2,
        }
    }
}
