//! Port of `tests/test_tones.c`: level sweep, two-tone pairs, chirp, extreme
//! parameter saturation (both float and fixed-point synthesizers), and white
//! noise unvoiced classification.

use vocals::analysis::{num_harmonics, Analyzer};
use vocals::fft::Fft;
use vocals::synthesis::Synth;
use vocals::synthesis_fx::SynthFx;
use vocals::{Params, DELAY, F0_MAX, F0_MIN, FRAME, FS};

const SFFT: usize = 8192;

fn codec_run(input: &[i16], output: &mut [i16]) {
    let mut an = Analyzer::new();
    let mut sy = Synth::new(1);
    let mut p = Params::default();
    for (inp, out) in input
        .as_chunks::<FRAME>()
        .0
        .iter()
        .zip(output.as_chunks_mut::<FRAME>().0.iter_mut())
    {
        an.analyze(inp, &mut p);
        sy.synthesize(&p, out);
    }
}

fn spectrum(fft: &Fft, x: &[i16], ps: &mut [f64; SFFT / 2 + 1]) {
    let mut re = vec![0.0f32; SFFT];
    let mut im = vec![0.0f32; SFFT];
    let mut wsum = 0.0f64;
    let len = x.len();
    for (n, &xn) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / len as f64).cos();
        re[n] = (xn as f64 * w) as f32;
        wsum += w * w;
    }
    fft.run(&mut re, &mut im, false);
    for n in 0..=SFFT / 2 {
        ps[n] = 2.0 * (re[n] as f64 * re[n] as f64 + im[n] as f64 * im[n] as f64)
            / (wsum * SFFT as f64);
    }
}

fn band_db(ps: &[f64; SFFT / 2 + 1], f: f64, bw: f64, amp: f64) -> f64 {
    let mut s = 0.0f64;
    let bin = FS as f64 / SFFT as f64;
    for (k, &pk) in ps.iter().enumerate().take(SFFT / 2).skip(1) {
        if (k as f64 * bin - f).abs() <= bw {
            s += pk;
        }
    }
    10.0 * (s / (amp * amp / 2.0) + 1e-12).log10()
}

#[test]
fn levels() {
    let fft = Fft::new(SFFT).unwrap();
    let dbfs = [-50.0, -40.0, -30.0, -20.0, -10.0, -6.0, -3.0, -1.0];
    let n = FS as usize;
    let mut input = vec![0i16; n];
    let mut output = vec![0i16; n];
    let mut ps = [0.0f64; SFFT / 2 + 1];

    for &db in &dbfs {
        let a = 32767.0 * 10.0f64.powf(db / 20.0);
        for (j, s) in input.iter_mut().enumerate() {
            *s = (a * (2.0 * std::f64::consts::PI * 1000.0 * j as f64 / FS as f64).sin())
                .round_ties_even() as i16;
        }
        codec_run(&input, &mut output);
        spectrum(&fft, &output[2400..7200], &mut ps);
        let lv = band_db(&ps, 1000.0, 40.0, a);
        assert!(lv.abs() <= 1.0, "level {db:+5.1} dBFS: output {lv:+5.2} dB");
    }
}

#[test]
fn two_tone() {
    let fft = Fft::new(SFFT).unwrap();
    let pairs = [
        (300.0, 900.0),
        (500.0, 1500.0),
        (250.0, 2000.0),
        (400.0, 2800.0),
        (200.0, 600.0),
        (350.0, 1050.0),
    ];
    let n = FS as usize;
    let a = 6000.0f64;
    let mut input = vec![0i16; n];
    let mut output = vec![0i16; n];
    let mut ps = [0.0f64; SFFT / 2 + 1];

    for &(f1, f2) in &pairs {
        for (j, s) in input.iter_mut().enumerate() {
            let v = a * (2.0 * std::f64::consts::PI * f1 * j as f64 / FS as f64).sin()
                + a * (2.0 * std::f64::consts::PI * f2 * j as f64 / FS as f64).sin();
            *s = v.round_ties_even() as i16;
        }
        codec_run(&input, &mut output);
        spectrum(&fft, &output[2400..7200], &mut ps);
        let l1 = band_db(&ps, f1, 40.0, a);
        let l2 = band_db(&ps, f2, 40.0, a);
        assert!(
            l1.abs() <= 1.5 && l2.abs() <= 1.5,
            "two-tone {f1}+{f2}: {l1:+.2}/{l2:+.2} dB"
        );
    }
}

#[test]
fn chirp() {
    let fft = Fft::new(SFFT).unwrap();
    let n = 3 * FS as usize;
    let mut input = vec![0i16; n];
    let mut output = vec![0i16; n];
    let mut pin = vec![0.0f64; SFFT / 2 + 1];
    let mut pout = vec![0.0f64; SFFT / 2 + 1];
    let mut ps = [0.0f64; SFFT / 2 + 1];
    let (f0, f1, t_dur) = (100.0f64, 3000.0f64, n as f64 / FS as f64);

    for (j, s) in input.iter_mut().enumerate() {
        let t = j as f64 / FS as f64;
        *s = (8000.0
            * (2.0 * std::f64::consts::PI * (f0 * t + 0.5 * (f1 - f0) / t_dur * t * t)).sin())
        .round_ties_even() as i16;
    }
    codec_run(&input, &mut output);

    let delay = DELAY as usize;
    let nseg = (n - delay - 1024) / 512;
    for seg in 0..nseg {
        spectrum(&fft, &input[seg * 512..seg * 512 + 1024], &mut ps);
        for k in 0..=SFFT / 2 {
            pin[k] += ps[k];
        }
        spectrum(
            &fft,
            &output[delay + seg * 512..delay + seg * 512 + 1024],
            &mut ps,
        );
        for k in 0..=SFFT / 2 {
            pout[k] += ps[k];
        }
    }
    let bin = FS as f64 / SFFT as f64;
    for b in (200..2900).step_by(100) {
        let mut si = 0.0;
        let mut so = 0.0;
        for k in 0..=SFFT / 2 {
            let f = k as f64 * bin;
            if f >= b as f64 && f < (b + 100) as f64 {
                si += pin[k];
                so += pout[k];
            }
        }
        let d = 10.0 * (so / si).log10();
        assert!(d.abs() <= 2.0, "chirp band {b}-{} Hz: {d:+.2} dB", b + 100);
    }
}

#[test]
fn extremes_float_and_fixed() {
    let mut sy = Synth::new(1);
    let mut sy_fx = SynthFx::new(1);
    let hz = [F0_MIN, 150.0f32, F0_MAX];
    for mode in 0..3 {
        for f in 0..30 {
            let mut p = Params::default();
            p.w0 = 2.0f32 * std::f64::consts::PI as f32 * hz[f % 3] / FS as f32;
            p.l = num_harmonics(p.w0);
            for l in 1..=p.l as usize {
                p.amp[l] = 1e9f32;
                p.voiced[l] = match mode {
                    0 => 1,
                    1 => 0,
                    _ => ((l + f) & 1) as u8,
                };
            }
            let mut out = [0i16; FRAME];
            let mut out_fx = [0i16; FRAME];
            sy.synthesize(&p, &mut out);
            sy_fx.synthesize(&p, &mut out_fx);
            if f > 1 {
                let sat_fl = out.iter().filter(|&&x| x == 32767 || x == -32768).count();
                let sat_fx = out_fx
                    .iter()
                    .filter(|&&x| x == 32767 || x == -32768)
                    .count();
                assert!(sat_fl >= FRAME / 8, "float extreme mode={mode} f={f}");
                assert!(sat_fx >= FRAME / 8, "fixed extreme mode={mode} f={f}");
            }
        }
    }
}

#[test]
fn noise_classified_unvoiced() {
    let mut r = 1u32;
    for db in (-70..=-20).step_by(10) {
        let mut an = Analyzer::new();
        let a = 32768.0 * 10.0f64.powf(db as f64 / 20.0);
        let mut nv = 0usize;
        let mut nb = 0usize;
        let mut input = [0i16; FRAME];
        let mut p = Params::default();
        for f in 0..150 {
            for s in &mut input {
                let mut g = -2.0f64;
                for _ in 0..4 {
                    r = r.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    g += (r >> 8) as f64 / 16_777_216.0;
                }
                *s = (a * g * 1.732_050_8).round_ties_even() as i16;
            }
            an.analyze(&input, &mut p);
            if f < 10 {
                continue;
            }
            for &v in &p.voiced[1..=p.l as usize] {
                nv += v as usize;
                nb += 1;
            }
        }
        assert!(nv * 20 <= nb, "noise {db} dBFS: {nv}/{nb} voiced");
    }
}
