//! Pure-Rust vectorized quicksort (AVX2 in-place SIMD partitioning + parallel
//! divide-and-conquer via `std::thread::scope`) for `(key: i64, idx: u32)` SoA arrays.
//!
//! Falls back cleanly to scalar 3-way quicksort on non-AVX2 targets.

const SMALL_THRESHOLD: usize = 24;
const PARALLEL_THRESHOLD: usize = 32_768;

/// Sort `keys` in ascending `i64` order while permuting `idxs` identically.
/// Uses AVX2 vectorized partitioning on x86_64 when available, and parallelizes
/// across up to `threads` OS threads via `std::thread::scope`.
pub fn sort_key_idx(keys: &mut [i64], idxs: &mut [u32], threads: usize) {
    debug_assert_eq!(keys.len(), idxs.len());
    if keys.len() <= 1 {
        return;
    }
    let threads = threads.max(1);
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability verified above.
            unsafe {
                sort_avx2_par(keys, idxs, threads);
            }
            return;
        }
    }
    sort_scalar_par(keys, idxs, threads);
}

/// Convert unsigned `u64` into order-preserving `i64` (flipping the sign bit).
#[inline(always)]
pub fn u64_to_sortable_i64(v: u64) -> i64 {
    (v ^ (1u64 << 63)) as i64
}

/// Convert `i64` to descending order-preserving `i64`.
#[inline(always)]
pub fn reverse_sortable_i64(v: i64) -> i64 {
    let u = (v as u64) ^ (1u64 << 63);
    ((!u) ^ (1u64 << 63)) as i64
}

#[inline]
fn insertion_sort(keys: &mut [i64], idxs: &mut [u32]) {
    let n = keys.len();
    for i in 1..n {
        let k = keys[i];
        let id = idxs[i];
        let mut j = i;
        while j > 0 && keys[j - 1] > k {
            keys[j] = keys[j - 1];
            idxs[j] = idxs[j - 1];
            j -= 1;
        }
        keys[j] = k;
        idxs[j] = id;
    }
}

#[inline]
fn median3(a: i64, b: i64, c: i64) -> i64 {
    if a < b {
        if b < c {
            b
        } else if a < c {
            c
        } else {
            a
        }
    } else if a < c {
        a
    } else if b < c {
        c
    } else {
        b
    }
}

#[inline]
fn choose_pivot(keys: &[i64]) -> i64 {
    let n = keys.len();
    let mid = n / 2;
    if n >= 128 {
        let s = n / 8;
        let a = median3(keys[0], keys[s], keys[s * 2]);
        let b = median3(keys[mid - s], keys[mid], keys[mid + s]);
        let c = median3(keys[n - 1 - s * 2], keys[n - 1 - s], keys[n - 1]);
        median3(a, b, c)
    } else {
        median3(keys[0], keys[mid], keys[n - 1])
    }
}

/// Scalar 3-way Dutch National Flag partition: returns `(lt_end, gt_start)` such that
/// `keys[..lt_end] < pivot`, `keys[lt_end..gt_start] == pivot`, `keys[gt_start..] > pivot`.
fn partition_3way_scalar(keys: &mut [i64], idxs: &mut [u32], pivot: i64) -> (usize, usize) {
    let mut lt = 0usize;
    let mut i = 0usize;
    let mut gt = keys.len();
    while i < gt {
        let k = keys[i];
        if k < pivot {
            keys.swap(lt, i);
            idxs.swap(lt, i);
            lt += 1;
            i += 1;
        } else if k > pivot {
            gt -= 1;
            keys.swap(i, gt);
            idxs.swap(i, gt);
        } else {
            i += 1;
        }
    }
    (lt, gt)
}

fn sort_scalar_par(mut keys: &mut [i64], mut idxs: &mut [u32], threads: usize) {
    while keys.len() > SMALL_THRESHOLD {
        let pivot = choose_pivot(keys);
        let (lt, gt) = partition_3way_scalar(keys, idxs, pivot);
        let right_len = keys.len() - gt;
        if threads > 1 && keys.len() >= PARALLEL_THRESHOLD && lt >= 4096 && right_len >= 4096 {
            let left_threads = ((threads * lt) / (lt + right_len)).clamp(1, threads - 1);
            let right_threads = threads - left_threads;
            let (k_left, k_rest) = keys.split_at_mut(lt);
            let (_, k_right) = k_rest.split_at_mut(gt - lt);
            let (i_left, i_rest) = idxs.split_at_mut(lt);
            let (_, i_right) = i_rest.split_at_mut(gt - lt);
            std::thread::scope(|s| {
                s.spawn(move || sort_scalar_par(k_left, i_left, left_threads));
                sort_scalar_par(k_right, i_right, right_threads);
            });
            return;
        }
        // Recurse on smaller partition, tail-loop on larger
        if lt < right_len {
            sort_scalar_par(&mut keys[..lt], &mut idxs[..lt], 1);
            keys = &mut keys[gt..];
            idxs = &mut idxs[gt..];
        } else {
            sort_scalar_par(&mut keys[gt..], &mut idxs[gt..], 1);
            keys = &mut keys[..lt];
            idxs = &mut idxs[..lt];
        }
    }
    insertion_sort(keys, idxs);
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use super::*;
    use std::arch::x86_64::*;

    /// Build 32-bit lane permutation table for `_mm256_permutevar8x32_epi32`
    /// packing the `1`-bits of a 4-bit mask to the LEFT (lanes 0..cnt).
    const fn build_perm_key_left() -> [[i32; 8]; 16] {
        let mut tbl = [[0i32; 8]; 16];
        let mut m = 0usize;
        while m < 16 {
            let mut pos = 0usize;
            let mut lane = 0usize;
            while lane < 4 {
                if (m & (1 << lane)) != 0 {
                    tbl[m][pos * 2] = (lane * 2) as i32;
                    tbl[m][pos * 2 + 1] = (lane * 2 + 1) as i32;
                    pos += 1;
                }
                lane += 1;
            }
            m += 1;
        }
        tbl
    }

    /// Build 32-bit lane permutation table packing the `1`-bits of a 4-bit mask
    /// to the RIGHT (lanes 4-cnt..4) so we can store at `write_r - 4`.
    const fn build_perm_key_right() -> [[i32; 8]; 16] {
        let mut tbl = [[0i32; 8]; 16];
        let mut m = 0usize;
        while m < 16 {
            let cnt = m.count_ones() as usize;
            let mut pos = 4 - cnt;
            let mut lane = 0usize;
            while lane < 4 {
                if (m & (1 << lane)) != 0 {
                    tbl[m][pos * 2] = (lane * 2) as i32;
                    tbl[m][pos * 2 + 1] = (lane * 2 + 1) as i32;
                    pos += 1;
                }
                lane += 1;
            }
            m += 1;
        }
        tbl
    }

    /// Build byte shuffle table for `_mm_shuffle_epi8` packing `1`-bits of a 4-bit mask
    /// of 4×`u32` elements to the LEFT (lanes 0..cnt).
    const fn build_perm_idx_left() -> [[u8; 16]; 16] {
        let mut tbl = [[0u8; 16]; 16];
        let mut m = 0usize;
        while m < 16 {
            let mut pos = 0usize;
            let mut lane = 0usize;
            while lane < 4 {
                if (m & (1 << lane)) != 0 {
                    let b = (lane * 4) as u8;
                    tbl[m][pos * 4] = b;
                    tbl[m][pos * 4 + 1] = b + 1;
                    tbl[m][pos * 4 + 2] = b + 2;
                    tbl[m][pos * 4 + 3] = b + 3;
                    pos += 1;
                }
                lane += 1;
            }
            m += 1;
        }
        tbl
    }

    /// Build byte shuffle table packing `1`-bits of a 4-bit mask of 4×`u32`
    /// elements to the RIGHT (lanes 4-cnt..4).
    const fn build_perm_idx_right() -> [[u8; 16]; 16] {
        let mut tbl = [[0u8; 16]; 16];
        let mut m = 0usize;
        while m < 16 {
            let cnt = m.count_ones() as usize;
            let mut pos = 4 - cnt;
            let mut lane = 0usize;
            while lane < 4 {
                if (m & (1 << lane)) != 0 {
                    let b = (lane * 4) as u8;
                    tbl[m][pos * 4] = b;
                    tbl[m][pos * 4 + 1] = b + 1;
                    tbl[m][pos * 4 + 2] = b + 2;
                    tbl[m][pos * 4 + 3] = b + 3;
                    pos += 1;
                }
                lane += 1;
            }
            m += 1;
        }
        tbl
    }

    static PERM_KEY_LEFT: [[i32; 8]; 16] = build_perm_key_left();
    static PERM_KEY_RIGHT: [[i32; 8]; 16] = build_perm_key_right();
    static PERM_IDX_LEFT: [[u8; 16]; 16] = build_perm_idx_left();
    static PERM_IDX_RIGHT: [[u8; 16]; 16] = build_perm_idx_right();

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn store_partitioned_vec(
        kv: __m256i,
        iv: __m128i,
        mask: usize,
        k_base: *mut i64,
        i_base: *mut u32,
        write_l: &mut usize,
        write_r: &mut usize,
    ) {
        let rmask = (!mask) & 0xF;
        let lcnt = mask.count_ones() as usize;
        let rcnt = 4 - lcnt;

        unsafe {
            let pk_l = _mm256_loadu_si256(PERM_KEY_LEFT.as_ptr().add(mask) as *const __m256i);
            let pk_r = _mm256_loadu_si256(PERM_KEY_RIGHT.as_ptr().add(rmask) as *const __m256i);
            let kl = _mm256_permutevar8x32_epi32(kv, pk_l);
            let kr = _mm256_permutevar8x32_epi32(kv, pk_r);

            let pi_l = _mm_loadu_si128(PERM_IDX_LEFT.as_ptr().add(mask) as *const __m128i);
            let pi_r = _mm_loadu_si128(PERM_IDX_RIGHT.as_ptr().add(rmask) as *const __m128i);
            let il = _mm_shuffle_epi8(iv, pi_l);
            let ir = _mm_shuffle_epi8(iv, pi_r);

            _mm256_storeu_si256(k_base.add(*write_l) as *mut __m256i, kl);
            _mm_storeu_si128(i_base.add(*write_l) as *mut __m128i, il);
            *write_l += lcnt;

            _mm256_storeu_si256(k_base.add(*write_r - 4) as *mut __m256i, kr);
            _mm_storeu_si128(i_base.add(*write_r - 4) as *mut __m128i, ir);
            *write_r -= rcnt;
        }
    }

    /// AVX2 in-place vectorized 2-way partition using a 2-vector buffer invariant.
    /// If `lt_mode` is true: left is `< pivot`, right is `>= pivot`.
    /// If `lt_mode` is false: left is `<= pivot`, right is `> pivot`.
    /// Returns the split index `mid`.
    #[target_feature(enable = "avx2")]
    unsafe fn partition_avx2(
        keys: &mut [i64],
        idxs: &mut [u32],
        pivot: i64,
        lt_mode: bool,
    ) -> usize {
        let n = keys.len();
        if n < 16 {
            let mut l = 0;
            for i in 0..n {
                let go_left = if lt_mode {
                    keys[i] < pivot
                } else {
                    keys[i] <= pivot
                };
                if go_left {
                    keys.swap(l, i);
                    idxs.swap(l, i);
                    l += 1;
                }
            }
            return l;
        }

        let k_base = keys.as_mut_ptr();
        let i_base = idxs.as_mut_ptr();
        let pv = _mm256_set1_epi64x(pivot);

        // Save the leftmost 4 and rightmost 4 elements to create 8 slots of headroom.
        // Invariant: (read_l - write_l) + (write_r - read_r) == 8 at the start of every step.
        let (init_kl, init_il, init_kr, init_ir) = unsafe {
            (
                _mm256_loadu_si256(k_base as *const __m256i),
                _mm_loadu_si128(i_base as *const __m128i),
                _mm256_loadu_si256(k_base.add(n - 4) as *const __m256i),
                _mm_loadu_si128(i_base.add(n - 4) as *const __m128i),
            )
        };

        let mut read_l = 4usize;
        let mut read_r = n - 4;
        let mut write_l = 0usize;
        let mut write_r = n;

        while read_l + 4 <= read_r {
            let (kv, iv) = if read_l - write_l <= write_r - read_r {
                let pair = unsafe {
                    (
                        _mm256_loadu_si256(k_base.add(read_l) as *const __m256i),
                        _mm_loadu_si128(i_base.add(read_l) as *const __m128i),
                    )
                };
                read_l += 4;
                pair
            } else {
                read_r -= 4;
                unsafe {
                    (
                        _mm256_loadu_si256(k_base.add(read_r) as *const __m256i),
                        _mm_loadu_si128(i_base.add(read_r) as *const __m128i),
                    )
                }
            };

            let mask = if lt_mode {
                let cmp = _mm256_cmpgt_epi64(pv, kv);
                _mm256_movemask_pd(_mm256_castsi256_pd(cmp)) as usize
            } else {
                // kv <= pv  <=>  !(kv > pv)
                let cmp = _mm256_cmpgt_epi64(kv, pv);
                (!_mm256_movemask_pd(_mm256_castsi256_pd(cmp)) as usize) & 0xF
            };

            unsafe {
                store_partitioned_vec(kv, iv, mask, k_base, i_base, &mut write_l, &mut write_r);
            }
        }

        // Collect remaining 0..=3 unread elements + the 8 saved elements into small stack arrays.
        let mut rem_k = [0i64; 11];
        let mut rem_i = [0u32; 11];
        let mut rem_len = 0usize;
        while read_l < read_r {
            unsafe {
                rem_k[rem_len] = *k_base.add(read_l);
                rem_i[rem_len] = *i_base.add(read_l);
            }
            rem_len += 1;
            read_l += 1;
        }
        unsafe {
            _mm256_storeu_si256(rem_k.as_mut_ptr().add(rem_len) as *mut __m256i, init_kl);
            _mm_storeu_si128(rem_i.as_mut_ptr().add(rem_len) as *mut __m128i, init_il);
            rem_len += 4;
            _mm256_storeu_si256(rem_k.as_mut_ptr().add(rem_len) as *mut __m256i, init_kr);
            _mm_storeu_si128(rem_i.as_mut_ptr().add(rem_len) as *mut __m128i, init_ir);
            rem_len += 4;
        }

        debug_assert_eq!(write_r - write_l, rem_len);
        for t in 0..rem_len {
            let k = rem_k[t];
            let id = rem_i[t];
            let go_left = if lt_mode { k < pivot } else { k <= pivot };
            unsafe {
                if go_left {
                    *k_base.add(write_l) = k;
                    *i_base.add(write_l) = id;
                    write_l += 1;
                } else {
                    write_r -= 1;
                    *k_base.add(write_r) = k;
                    *i_base.add(write_r) = id;
                }
            }
        }
        debug_assert_eq!(write_l, write_r);
        write_l
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn sort_avx2_par(mut keys: &mut [i64], mut idxs: &mut [u32], threads: usize) {
        while keys.len() > SMALL_THRESHOLD {
            let pivot = choose_pivot(keys);
            // Partition into [< pivot] and [>= pivot]
            let mid = unsafe { partition_avx2(keys, idxs, pivot, true) };

            let (lt, gt) = if mid == 0
                || mid == keys.len()
                || mid * 8 < keys.len()
                || (keys.len() - mid) * 8 < keys.len()
            {
                // Heavy duplicates or skewed pivot: isolate `== pivot` on the right side
                let eq_end = mid + unsafe { partition_avx2(&mut keys[mid..], &mut idxs[mid..], pivot, false) };
                (mid, eq_end)
            } else {
                (mid, mid)
            };

            let right_len = keys.len() - gt;
            if threads > 1
                && keys.len() >= PARALLEL_THRESHOLD
                && lt >= 4096
                && right_len >= 4096
            {
                let left_threads = ((threads * lt) / (lt + right_len)).clamp(1, threads - 1);
                let right_threads = threads - left_threads;
                let (k_left, k_rest) = keys.split_at_mut(lt);
                let (_, k_right) = k_rest.split_at_mut(gt - lt);
                let (i_left, i_rest) = idxs.split_at_mut(lt);
                let (_, i_right) = i_rest.split_at_mut(gt - lt);
                std::thread::scope(|s| {
                    s.spawn(move || unsafe { sort_avx2_par(k_left, i_left, left_threads) });
                    unsafe { sort_avx2_par(k_right, i_right, right_threads) };
                });
                return;
            }

            if lt < right_len {
                if lt > 1 {
                    unsafe { sort_avx2_par(&mut keys[..lt], &mut idxs[..lt], 1) };
                }
                keys = &mut keys[gt..];
                idxs = &mut idxs[gt..];
            } else {
                if right_len > 1 {
                    unsafe { sort_avx2_par(&mut keys[gt..], &mut idxs[gt..], 1) };
                }
                keys = &mut keys[..lt];
                idxs = &mut idxs[..lt];
            }
        }
        insertion_sort(keys, idxs);
    }
}

#[cfg(target_arch = "x86_64")]
use avx2::sort_avx2_par;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vqsort_random_and_duplicates() {
        let mut state: u64 = 0x1234_5678_9abc_def0;
        let mut next_u64 = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        for &n in &[0usize, 1, 2, 15, 16, 17, 25, 100, 1000, 100_000] {
            let mut keys: Vec<i64> = (0..n).map(|_| next_u64() as i64).collect();
            let mut idxs: Vec<u32> = (0..n as u32).collect();
            let mut expected: Vec<(i64, u32)> =
                keys.iter().copied().zip(idxs.iter().copied()).collect();
            expected.sort_unstable_by_key(|&(k, _)| k);

            sort_key_idx(&mut keys, &mut idxs, 4);
            for i in 0..n {
                assert_eq!(keys[i], expected[i].0, "mismatch at {i} for n={n}");
            }
            // Verify permutation integrity
            let mut seen = vec![false; n];
            for &id in &idxs {
                let u = id as usize;
                assert!(!seen[u]);
                seen[u] = true;
            }
        }

        // All-equal stress test
        let mut keys = vec![42i64; 50_000];
        let mut idxs: Vec<u32> = (0..50_000u32).collect();
        sort_key_idx(&mut keys, &mut idxs, 4);
        assert!(keys.iter().all(|&k| k == 42));
    }
}
