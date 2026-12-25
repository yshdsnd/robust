use std::cmp::Ordering;

/// Pure-Rust arbitrary-precision unsigned integer (base 10^9, little-endian limbs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigUint {
    limbs: Vec<u32>,
}

const BASE: u64 = 1_000_000_000;

impl BigUint {
    pub fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub fn from_u64(mut v: u64) -> Self {
        let mut limbs = Vec::new();
        while v > 0 {
            limbs.push((v % BASE) as u32);
            v /= BASE;
        }
        Self { limbs }
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub fn to_u64(&self) -> Option<u64> {
        let mut res = 0u128;
        for &l in self.limbs.iter().rev() {
            res = res * (BASE as u128) + (l as u128);
            if res > u64::MAX as u128 {
                return None;
            }
        }
        Some(res as u64)
    }

    pub fn from_dec_str(s: &str) -> Self {
        let mut val = Self::zero();
        for ch in s.bytes() {
            if ch.is_ascii_digit() {
                val = val.mul_u32(10).add_u32((ch - b'0') as u32);
            }
        }
        val
    }

    pub fn to_dec_string(&self) -> String {
        if self.is_zero() {
            return "0".to_string();
        }
        let mut s = format!("{}", self.limbs.last().unwrap());
        for &l in self.limbs[..self.limbs.len() - 1].iter().rev() {
            s.push_str(&format!("{l:09}"));
        }
        s
    }

    pub fn cmp_mag(&self, other: &Self) -> Ordering {
        if self.limbs.len() != other.limbs.len() {
            return self.limbs.len().cmp(&other.limbs.len());
        }
        for (&a, &b) in self.limbs.iter().rev().zip(other.limbs.iter().rev()) {
            if a != b {
                return a.cmp(&b);
            }
        }
        Ordering::Equal
    }

    pub fn add(&self, other: &Self) -> Self {
        let n = self.limbs.len().max(other.limbs.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u64;
        for i in 0..n {
            let a = *self.limbs.get(i).unwrap_or(&0) as u64;
            let b = *other.limbs.get(i).unwrap_or(&0) as u64;
            let sum = a + b + carry;
            out.push((sum % BASE) as u32);
            carry = sum / BASE;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        Self { limbs: out }
    }

    pub fn add_u32(&self, v: u32) -> Self {
        if v == 0 {
            return self.clone();
        }
        self.add(&Self::from_u64(v as u64))
    }

    /// Assumes self >= other
    pub fn sub(&self, other: &Self) -> Self {
        let mut out = Vec::with_capacity(self.limbs.len());
        let mut borrow = 0i64;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i] as i64;
            let b = *other.limbs.get(i).unwrap_or(&0) as i64;
            let mut diff = a - b - borrow;
            if diff < 0 {
                diff += BASE as i64;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(diff as u32);
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    pub fn mul_u32(&self, m: u32) -> Self {
        if self.is_zero() || m == 0 {
            return Self::zero();
        }
        let mut out = Vec::with_capacity(self.limbs.len() + 1);
        let mut carry = 0u64;
        let m64 = m as u64;
        for &l in &self.limbs {
            let prod = (l as u64) * m64 + carry;
            out.push((prod % BASE) as u32);
            carry = prod / BASE;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        Self { limbs: out }
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut out = vec![0u64; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let a64 = a as u64;
            let mut carry = 0u64;
            for (j, &b) in other.limbs.iter().enumerate() {
                let cur = out[i + j] + a64 * (b as u64) + carry;
                out[i + j] = cur % BASE;
                carry = cur / BASE;
            }
            let mut k = i + other.limbs.len();
            while carry > 0 {
                let cur = out[k] + carry;
                out[k] = cur % BASE;
                carry = cur / BASE;
                k += 1;
            }
        }
        let mut res = Self {
            limbs: out.into_iter().map(|x| x as u32).collect(),
        };
        res.trim();
        res
    }

    pub fn mul_pow10(&self, k: usize) -> Self {
        if self.is_zero() || k == 0 {
            return self.clone();
        }
        let whole_limbs = k / 9;
        let rem_digits = k % 9;
        let mut mult = 1u32;
        for _ in 0..rem_digits {
            mult *= 10;
        }
        let shifted = if mult > 1 { self.mul_u32(mult) } else { self.clone() };
        if whole_limbs == 0 {
            return shifted;
        }
        let mut limbs = vec![0u32; whole_limbs];
        limbs.extend(shifted.limbs);
        Self { limbs }
    }

    pub fn div_rem_u32(&self, d: u32) -> (Self, u32) {
        let mut q = vec![0u32; self.limbs.len()];
        let mut rem = 0u64;
        let d64 = d as u64;
        for i in (0..self.limbs.len()).rev() {
            let cur = rem * BASE + self.limbs[i] as u64;
            q[i] = (cur / d64) as u32;
            rem = cur % d64;
        }
        let mut res = Self { limbs: q };
        res.trim();
        (res, rem as u32)
    }

    pub fn div_rem(&self, divisor: &Self) -> Result<(Self, Self), String> {
        if divisor.is_zero() {
            return Err("divide by zero".to_string());
        }
        match self.cmp_mag(divisor) {
            Ordering::Less => return Ok((Self::zero(), self.clone())),
            Ordering::Equal => return Ok((Self::from_u64(1), Self::zero())),
            Ordering::Greater => {}
        }
        if divisor.limbs.len() == 1 {
            let (q, r) = self.div_rem_u32(divisor.limbs[0]);
            return Ok((q, Self::from_u64(r as u64)));
        }

        // Long division in base 10^9 using binary search per limb
        let mut q_limbs = vec![0u32; self.limbs.len()];
        let mut rem = Self::zero();
        for i in (0..self.limbs.len()).rev() {
            if !rem.is_zero() {
                rem.limbs.insert(0, self.limbs[i]);
            } else if self.limbs[i] != 0 {
                rem.limbs.push(self.limbs[i]);
            }
            if rem.cmp_mag(divisor) == Ordering::Less {
                q_limbs[i] = 0;
                continue;
            }
            let mut lo = 1u64;
            let mut hi = BASE - 1;
            let mut best = 0u32;
            while lo <= hi {
                let mid = (lo + hi) / 2;
                let prod = divisor.mul_u32(mid as u32);
                match prod.cmp_mag(&rem) {
                    Ordering::Less | Ordering::Equal => {
                        best = mid as u32;
                        lo = mid + 1;
                    }
                    Ordering::Greater => {
                        hi = mid - 1;
                    }
                }
            }
            q_limbs[i] = best;
            if best > 0 {
                let prod = divisor.mul_u32(best);
                rem = rem.sub(&prod);
            }
        }
        let mut q = Self { limbs: q_limbs };
        q.trim();
        Ok((q, rem))
    }

    pub fn isqrt(&self) -> Self {
        if self.is_zero() {
            return Self::zero();
        }
        let s = self.to_dec_string();
        let half = s.len().div_ceil(2);
        let mut x = Self::from_u64(1).mul_pow10(half);
        let two = Self::from_u64(2);
        loop {
            let (q, _) = self.div_rem(&x).unwrap();
            let next = x.add(&q).div_rem(&two).unwrap().0;
            if next.cmp_mag(&x) != Ordering::Less {
                return x;
            }
            x = next;
        }
    }
}

/// Arbitrary-precision signed decimal number: value = (-1)^neg * mag * 10^(-scale)
#[derive(Debug, Clone)]
pub struct BigDec {
    pub neg: bool,
    pub mag: BigUint,
    pub scale: usize,
}

impl BigDec {
    pub fn zero() -> Self {
        Self {
            neg: false,
            mag: BigUint::zero(),
            scale: 0,
        }
    }

    pub fn from_i64(v: i64) -> Self {
        Self {
            neg: v < 0,
            mag: BigUint::from_u64(v.unsigned_abs()),
            scale: 0,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_zero()
    }

    fn normalize_sign(mut self) -> Self {
        if self.mag.is_zero() {
            self.neg = false;
        }
        self
    }

    pub fn negate(&self) -> Self {
        if self.is_zero() {
            self.clone()
        } else {
            Self {
                neg: !self.neg,
                mag: self.mag.clone(),
                scale: self.scale,
            }
        }
    }

    pub fn abs(&self) -> Self {
        Self {
            neg: false,
            mag: self.mag.clone(),
            scale: self.scale,
        }
    }

    pub fn rescale(&self, new_scale: usize) -> Self {
        if new_scale == self.scale {
            return self.clone();
        }
        if new_scale > self.scale {
            Self {
                neg: self.neg,
                mag: self.mag.mul_pow10(new_scale - self.scale),
                scale: new_scale,
            }
            .normalize_sign()
        } else {
            let diff = self.scale - new_scale;
            let div = BigUint::from_u64(1).mul_pow10(diff);
            let (q, _) = self.mag.div_rem(&div).unwrap();
            Self {
                neg: self.neg,
                mag: q,
                scale: new_scale,
            }
            .normalize_sign()
        }
    }

    pub fn parse_in_base(s: &str, ibase: u32) -> Result<Self, String> {
        let s = s.trim();
        let (neg, rest) = if let Some(r) = s.strip_prefix('-').or_else(|| s.strip_prefix('_')) {
            (true, r)
        } else {
            (false, s)
        };

        let (int_part, frac_part) = match rest.split_once('.') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };

        if ibase == 10 {
            let scale = frac_part.map(|f| f.len()).unwrap_or(0);
            let mut combined = String::with_capacity(int_part.len() + scale);
            combined.push_str(int_part);
            if let Some(f) = frac_part {
                combined.push_str(f);
            }
            let mag = BigUint::from_dec_str(&combined);
            return Ok(Self { neg, mag, scale }.normalize_sign());
        }

        let digit_val = |c: char| -> Option<u32> {
            match c {
                '0'..='9' => Some((c as u8 - b'0') as u32),
                'A'..='F' => Some((c as u8 - b'A' + 10) as u32),
                _ => None,
            }
        };

        let mut int_mag = BigUint::zero();
        for ch in int_part.chars() {
            let d = digit_val(ch).ok_or_else(|| format!("invalid digit `{ch}'"))?;
            int_mag = int_mag.mul_u32(ibase).add_u32(d);
        }

        if let Some(frac) = frac_part {
            if !frac.is_empty() {
                let scale = frac.len();
                let mut frac_num = BigUint::zero();
                let mut denom = BigUint::from_u64(1);
                for ch in frac.chars() {
                    let d = digit_val(ch).ok_or_else(|| format!("invalid digit `{ch}'"))?;
                    frac_num = frac_num.mul_u32(ibase).add_u32(d);
                    denom = denom.mul_u32(ibase);
                }
                let scaled_num = frac_num.mul_pow10(scale);
                let (q, _) = scaled_num.div_rem(&denom)?;
                let total = int_mag.mul_pow10(scale).add(&q);
                return Ok(Self {
                    neg,
                    mag: total,
                    scale,
                }
                .normalize_sign());
            }
        }

        Ok(Self {
            neg,
            mag: int_mag,
            scale: 0,
        }
        .normalize_sign())
    }

    pub fn cmp_val(&self, other: &Self) -> Ordering {
        if self.is_zero() && other.is_zero() {
            return Ordering::Equal;
        }
        if self.neg != other.neg {
            return if self.neg { Ordering::Less } else { Ordering::Greater };
        }
        let s = self.scale.max(other.scale);
        let a = self.rescale(s);
        let b = other.rescale(s);
        let mag_ord = a.mag.cmp_mag(&b.mag);
        if self.neg { mag_ord.reverse() } else { mag_ord }
    }

    pub fn add(&self, other: &Self) -> Self {
        let s = self.scale.max(other.scale);
        let a = self.rescale(s);
        let b = other.rescale(s);
        if a.neg == b.neg {
            Self {
                neg: a.neg,
                mag: a.mag.add(&b.mag),
                scale: s,
            }
            .normalize_sign()
        } else {
            match a.mag.cmp_mag(&b.mag) {
                Ordering::Greater | Ordering::Equal => Self {
                    neg: a.neg,
                    mag: a.mag.sub(&b.mag),
                    scale: s,
                }
                .normalize_sign(),
                Ordering::Less => Self {
                    neg: b.neg,
                    mag: b.mag.sub(&a.mag),
                    scale: s,
                }
                .normalize_sign(),
            }
        }
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.negate())
    }

    pub fn mul(&self, other: &Self, cur_scale: usize) -> Self {
        let full_scale = self.scale + other.scale;
        let target_scale = full_scale.min(cur_scale.max(self.scale).max(other.scale));
        let prod = Self {
            neg: self.neg ^ other.neg,
            mag: self.mag.mul(&other.mag),
            scale: full_scale,
        };
        prod.rescale(target_scale)
    }

    pub fn div(&self, other: &Self, cur_scale: usize) -> Result<Self, String> {
        if other.is_zero() {
            return Err("divide by zero".to_string());
        }
        let num_shift = cur_scale + other.scale;
        let (num, den) = if num_shift >= self.scale {
            (self.mag.mul_pow10(num_shift - self.scale), other.mag.clone())
        } else {
            (self.mag.clone(), other.mag.mul_pow10(self.scale - num_shift))
        };
        let (q, _) = num.div_rem(&den)?;
        Ok(Self {
            neg: self.neg ^ other.neg,
            mag: q,
            scale: cur_scale,
        }
        .normalize_sign())
    }

    pub fn rem(&self, other: &Self, cur_scale: usize) -> Result<Self, String> {
        let q = self.div(other, cur_scale)?;
        let prod = q.mul(other, cur_scale.max(self.scale).max(other.scale));
        Ok(self.sub(&prod))
    }

    pub fn pow(&self, exp: &Self, cur_scale: usize) -> Result<Self, String> {
        let exp_int = exp.rescale(0);
        let Some(mut e) = exp_int.mag.to_u64() else {
            return Err("exponent too large".to_string());
        };
        let neg_exp = exp_int.neg && e > 0;
        let mut base = self.clone();
        let mut acc = Self::from_i64(1);
        let work_scale = if neg_exp {
            cur_scale
        } else {
            (self.scale.saturating_mul(e as usize)).min(cur_scale.max(self.scale))
        };
        while e > 0 {
            if e & 1 == 1 {
                acc = acc.mul(&base, work_scale);
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(&base, work_scale);
            }
        }
        if neg_exp {
            Self::from_i64(1).div(&acc, cur_scale)
        } else {
            Ok(acc)
        }
    }

    pub fn sqrt(&self, cur_scale: usize) -> Result<Self, String> {
        if self.neg && !self.is_zero() {
            return Err("square root of negative number".to_string());
        }
        let target_scale = cur_scale.max(self.scale);
        let need_scale = target_scale * 2;
        let scaled = self.rescale(need_scale);
        let root = scaled.mag.isqrt();
        Ok(Self {
            neg: false,
            mag: root,
            scale: target_scale,
        }
        .normalize_sign())
    }

    pub fn to_i64_trunc(&self) -> Option<i64> {
        let t = self.rescale(0);
        let u = t.mag.to_u64()?;
        if t.neg {
            Some(-(u as i64))
        } else {
            Some(u as i64)
        }
    }

    pub fn to_f64(&self) -> f64 {
        self.format_dec().parse::<f64>().unwrap_or(0.0)
    }

    pub fn from_f64(v: f64, scale: usize) -> Self {
        let s = format!("{v:.scale$}");
        Self::parse_in_base(&s, 10).unwrap_or_else(|_| Self::zero())
    }

    pub fn format_dec(&self) -> String {
        let digits = self.mag.to_dec_string();
        let sign = if self.neg && !self.is_zero() { "-" } else { "" };
        if self.scale == 0 {
            return format!("{sign}{digits}");
        }
        if digits.len() <= self.scale {
            let zeros = "0".repeat(self.scale - digits.len());
            format!("{sign}.{zeros}{digits}")
        } else {
            let split = digits.len() - self.scale;
            format!("{sign}{}.{}", &digits[..split], &digits[split..])
        }
    }

    pub fn format_in_base(&self, obase: u32) -> String {
        if obase == 10 {
            return self.format_dec();
        }
        let sign = if self.neg && !self.is_zero() { "-" } else { "" };
        let int_part = self.rescale(0).mag;
        if int_part.is_zero() {
            return "0".to_string();
        }
        let mut digits = Vec::new();
        let mut cur = int_part;
        while !cur.is_zero() {
            let (q, r) = cur.div_rem_u32(obase);
            digits.push(r);
            cur = q;
        }
        digits.reverse();
        if obase <= 16 {
            let s: String = digits
                .into_iter()
                .map(|d| match d {
                    0..=9 => (b'0' + d as u8) as char,
                    _ => (b'A' + (d - 10) as u8) as char,
                })
                .collect();
            format!("{sign}{s}")
        } else {
            let width = (obase - 1).to_string().len();
            let s: Vec<String> = digits.into_iter().map(|d| format!("{d:0width$}")).collect();
            format!("{sign} {}", s.join(" "))
        }
    }

    pub fn digit_length(&self) -> usize {
        if self.is_zero() {
            return self.scale.max(1);
        }
        let d = self.mag.to_dec_string();
        d.len().max(self.scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifty_digit_arithmetic() {
        let a = BigDec::parse_in_base("123456789012345678901234567890", 10).unwrap();
        let b = BigDec::parse_in_base("987654321098765432109876543210", 10).unwrap();
        assert_eq!(a.add(&b).format_dec(), "1111111110111111111011111111100");
        let two = BigDec::from_i64(2);
        let root2 = two.sqrt(20).unwrap();
        assert_eq!(root2.format_dec(), "1.41421356237309504880");
    }
}
