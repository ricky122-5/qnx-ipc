//! A fixed-memory latency histogram: log-linear buckets from 1 ns to ~68 s,
//! no allocation after construction, so it is safe to record into from a
//! real-time loop.

/// Sub-buckets per power of two. 16 gives about 6% resolution.
const SUB: usize = 16;
const POWERS: usize = 36;

#[derive(Clone)]
pub struct Histogram {
    buckets: Box<[u64; SUB * POWERS]>,
    count: u64,
    sum: u128,
    min: u64,
    max: u64,
}

impl Default for Histogram {
    fn default() -> Self {
        Self::new()
    }
}

fn bucket_of(v: u64) -> usize {
    if v < SUB as u64 {
        return v as usize;
    }
    let p = 63 - v.leading_zeros() as usize; // floor(log2 v), >= 4
    let shift = p - 4; // SUB = 2^4
    let sub = ((v >> shift) as usize) & (SUB - 1);
    ((p - 3) * SUB + sub).min(SUB * POWERS - 1)
}

/// Smallest value that lands in bucket `b` (the bucket's lower edge).
fn bucket_floor(b: usize) -> u64 {
    if b < SUB {
        return b as u64;
    }
    let p = b / SUB + 3;
    let sub = (b % SUB) as u64;
    (SUB as u64 | sub) << (p - 4)
}

impl Histogram {
    pub fn new() -> Self {
        Histogram { buckets: Box::new([0; SUB * POWERS]), count: 0, sum: 0, min: u64::MAX, max: 0 }
    }

    pub fn record(&mut self, v: u64) {
        self.buckets[bucket_of(v)] += 1;
        self.count += 1;
        self.sum += v as u128;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
    }

    pub fn count(&self) -> u64 {
        self.count
    }
    pub fn min(&self) -> u64 {
        if self.count == 0 { 0 } else { self.min }
    }
    pub fn max(&self) -> u64 {
        self.max
    }
    pub fn mean(&self) -> u64 {
        if self.count == 0 { 0 } else { (self.sum / self.count as u128) as u64 }
    }

    /// Value at quantile `q` (0.0-1.0), accurate to the bucket width; the
    /// maximum is exact.
    pub fn quantile(&self, q: f64) -> u64 {
        if self.count == 0 {
            return 0;
        }
        if q >= 1.0 {
            return self.max;
        }
        let rank = ((q * self.count as f64).ceil() as u64).max(1);
        let mut seen = 0;
        for (b, n) in self.buckets.iter().enumerate() {
            seen += n;
            if seen >= rank {
                return bucket_floor(b).clamp(self.min, self.max);
            }
        }
        self.max
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// One line: `n=… min=… p50=… p99=… p99.9=… max=…` in microseconds.
    pub fn summary_us(&self) -> String {
        let us = |ns: u64| ns as f64 / 1000.0;
        format!(
            "n={} min={:.1}us p50={:.1}us p99={:.1}us p99.9={:.1}us max={:.1}us",
            self.count,
            us(self.min()),
            us(self.quantile(0.50)),
            us(self.quantile(0.99)),
            us(self.quantile(0.999)),
            us(self.max())
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_monotonic_and_tight() {
        let mut last = 0;
        for v in [0u64, 1, 15, 16, 17, 31, 32, 100, 1_000, 12_345, 1 << 30, 1 << 35] {
            let b = bucket_of(v);
            assert!(b >= last, "bucket order broke at {v}");
            last = b;
            let lo = bucket_floor(b);
            assert!(lo <= v, "{v} below its bucket floor {lo}");
            assert!(v - lo <= v / 16 + 1, "{v} too far from floor {lo}");
        }
    }

    #[test]
    fn quantiles() {
        let mut h = Histogram::new();
        for v in 1..=1000u64 {
            h.record(v * 1000);
        }
        assert_eq!(h.count(), 1000);
        assert_eq!(h.min(), 1000);
        assert_eq!(h.max(), 1_000_000);
        let p50 = h.quantile(0.5);
        assert!((470_000..=500_000).contains(&p50), "p50 {p50}");
        let p99 = h.quantile(0.99);
        assert!((930_000..=990_000).contains(&p99), "p99 {p99}");
        assert_eq!(h.quantile(1.0), 1_000_000);
    }

    #[test]
    fn empty() {
        let h = Histogram::new();
        assert_eq!((h.min(), h.max(), h.mean(), h.quantile(0.5)), (0, 0, 0, 0));
    }
}
