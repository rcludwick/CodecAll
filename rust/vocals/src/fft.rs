//! Iterative radix-2 decimation-in-time complex FFT (port of `src/fft.c`).

/// A precomputed FFT of one power-of-two size (`voc_fft`).
#[derive(Clone, Debug)]
pub struct Fft {
    n: usize,
    /// Bit-reversal permutation.
    rev: Vec<usize>,
    /// cos(2 pi k / n), k < n/2.
    cs: Vec<f32>,
    /// sin(2 pi k / n), k < n/2.
    sn: Vec<f32>,
}

impl Fft {
    /// `n` must be a power of two, at least 2; otherwise `None` (C returns
    /// NULL).
    pub fn new(n: usize) -> Option<Fft> {
        if n < 2 || n & (n - 1) != 0 {
            return None;
        }
        let mut bits = 0;
        while (1usize << bits) < n {
            bits += 1;
        }
        let rev = (0..n)
            .map(|i| {
                let mut r = 0;
                for b in 0..bits {
                    if i & (1 << b) != 0 {
                        r |= 1 << (bits - 1 - b);
                    }
                }
                r
            })
            .collect();
        let mut cs = Vec::with_capacity(n / 2);
        let mut sn = Vec::with_capacity(n / 2);
        for i in 0..n / 2 {
            // C: double a = 2.0 * M_PI * i / n;  (all double, left to right)
            let a = 2.0f64 * std::f64::consts::PI * i as f64 / n as f64;
            cs.push(a.cos() as f32);
            sn.push(a.sin() as f32);
        }
        Some(Fft { n, rev, cs, sn })
    }

    /// Transform size.
    pub fn size(&self) -> usize {
        self.n
    }

    /// In-place transform of split re/im arrays (at least `size()` long).
    ///
    /// - `inverse = false`: X\[k\] = sum x\[n\] e^{-j2pi kn/N}
    /// - `inverse = true`: x\[n\] = (1/N) sum X\[k\] e^{+j2pi kn/N}
    pub fn run(&self, re: &mut [f32], im: &mut [f32], inverse: bool) {
        let n = self.n;
        let re = &mut re[..n];
        let im = &mut im[..n];
        let sgn: f32 = if inverse { 1.0 } else { -1.0 };

        for (i, &r) in self.rev.iter().enumerate() {
            if r > i {
                re.swap(i, r);
                im.swap(i, r);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len >> 1;
            let step = n / len;
            let mut s = 0;
            while s < n {
                for k in 0..half {
                    let wr = self.cs[k * step];
                    let wi = sgn * self.sn[k * step];
                    let a = s + k;
                    let b = a + half;
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
                s += len;
            }
            len <<= 1;
        }
        if inverse {
            // C: float sc = 1.0f / n;  (int n converted to float)
            let sc = 1.0f32 / n as f32;
            for (x, y) in re.iter_mut().zip(im.iter_mut()) {
                *x *= sc;
                *y *= sc;
            }
        }
    }
}
