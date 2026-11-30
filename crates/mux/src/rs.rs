//! Reed-Solomon over GF(2^8), x^8+x^4+x^3+x^2+1 (as ODR's init_rs_char(8, 0x11d, first root, 1,
//! nroots, pad)): RS(204,188) of enhanced packet mode with the first root alpha^0, RS(255,207) of
//! EDI's fragment protection with the first root alpha^1.

struct Gf {
    exp: [u8; 512],
    log: [u8; 256],
}

fn gf() -> &'static Gf {
    static G: std::sync::OnceLock<Gf> = std::sync::OnceLock::new();
    G.get_or_init(|| {
        let mut g = Gf { exp: [0; 512], log: [0; 256] };
        let mut x: u16 = 1;
        for i in 0..255 {
            g.exp[i] = x as u8;
            g.log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11D;
            }
        }
        for i in 255..512 {
            g.exp[i] = g.exp[i - 255];
        }
        g
    })
}

fn mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let g = gf();
    g.exp[g.log[a as usize] as usize + g.log[b as usize] as usize]
}

fn generator(nroots: usize, first_root: usize) -> Vec<u8> {
    let mut p = vec![1u8];
    for i in 0..nroots {
        let root = gf().exp[first_root + i];
        let mut next = vec![0u8; p.len() + 1];
        for (j, &c) in p.iter().enumerate() {
            next[j] ^= c;
            next[j + 1] ^= mul(c, root);
        }
        p = next;
    }
    p
}

/// `nroots` parity bytes of `data`, the first root alpha^0.
pub fn parity(data: &[u8], nroots: usize) -> Vec<u8> {
    parity_from(data, nroots, 0)
}

/// `nroots` parity bytes of `data` for the code whose roots start at alpha^`first_root`.
pub fn parity_from(data: &[u8], nroots: usize, first_root: usize) -> Vec<u8> {
    let g = generator(nroots, first_root);
    let mut r = vec![0u8; nroots];
    for &d in data {
        let f = d ^ r[0];
        for i in 0..nroots - 1 {
            r[i] = r[i + 1] ^ mul(f, g[i + 1]);
        }
        r[nroots - 1] = mul(f, g[nroots]);
    }
    r
}

fn inv(a: u8) -> u8 {
    let g = gf();
    g.exp[255 - g.log[a as usize] as usize]
}

/// alpha^n
fn alpha(n: usize) -> u8 {
    gf().exp[n % 255]
}

/// The syndromes of a codeword: its value at each root (the first byte is the highest power).
fn syndromes(word: &[u8], nroots: usize, first_root: usize) -> Vec<u8> {
    (0..nroots).map(|j| word.iter().fold(0u8, |acc, &c| mul(acc, alpha(first_root + j)) ^ c)).collect()
}

/// Puts right the bytes of a codeword that are known to be missing (`erased`: their places, at
/// most `nroots` of them); the bytes there may hold anything. False: too many are missing, or the
/// rest of the word is damaged too.
pub fn repair(word: &mut [u8], erased: &[usize], nroots: usize, first_root: usize) -> bool {
    let n = word.len();
    if erased.len() > nroots || erased.iter().any(|&p| p >= n) {
        return false;
    }
    for &p in erased {
        word[p] = 0;
    }
    let s = syndromes(word, nroots, first_root);
    if s.iter().all(|&x| x == 0) {
        return true;
    }
    if erased.is_empty() {
        return false;
    }
    // the place p holds the coefficient of x^(n-1-p): its locator is alpha^(n-1-p)
    let x: Vec<u8> = erased.iter().map(|&p| alpha(n - 1 - p)).collect();
    // the locator polynomial of the missing places: the product of (1 + X x)
    let mut loc = vec![1u8];
    for &xk in &x {
        let mut next = vec![0u8; loc.len() + 1];
        for (i, &c) in loc.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= mul(c, xk);
        }
        loc = next;
    }
    // the evaluator: syndromes times locator, below x^nroots
    let mut omega = vec![0u8; nroots];
    for (i, &si) in s.iter().enumerate() {
        for (j, &lj) in loc.iter().enumerate() {
            if i + j < nroots {
                omega[i + j] ^= mul(si, lj);
            }
        }
    }
    let eval = |poly: &[u8], at: u8| poly.iter().rev().fold(0u8, |acc, &c| mul(acc, at) ^ c);
    // the derivative of the locator: its odd terms, one power down
    let deriv: Vec<u8> = loc.iter().enumerate().skip(1).map(|(i, &c)| if i % 2 == 1 { c } else { 0 }).collect();
    for (k, &p) in erased.iter().enumerate() {
        let xi = inv(x[k]);
        let d = eval(&deriv, xi);
        if d == 0 {
            return false;
        }
        // Forney: the value missing is X^(1 - first root) * omega(1/X) / locator'(1/X)
        let mut v = mul(eval(&omega, xi), inv(d));
        let log_x = gf().log[x[k] as usize] as usize;
        v = mul(v, alpha((255 + log_x - (first_root * log_x) % 255) % 255));
        word[p] = v;
    }
    syndromes(word, nroots, first_root).iter().all(|&x| x == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_bytes_are_put_right() {
        // RS(255,207) with the first root alpha^1, as the fragments of EDI are protected
        let data: Vec<u8> = (0..207).map(|i| (i * 7 + 3) as u8).collect();
        let mut word: Vec<u8> = data.iter().copied().chain(parity_from(&data, 48, 1)).collect();
        assert!(syndromes(&word, 48, 1).iter().all(|&x| x == 0));
        let whole = word.clone();
        // 48 bytes gone, in the data and in the parity
        let erased: Vec<usize> = (0..48).map(|i| (i * 5 + 2) % 255).collect();
        for &p in &erased {
            word[p] = 0xEE;
        }
        assert!(repair(&mut word, &erased, 48, 1));
        assert_eq!(word, whole);
        // one more than the parity can make good
        let mut erased = erased;
        erased.push(250);
        assert!(!repair(&mut word.clone(), &erased, 48, 1));
        // a byte damaged that nobody told of: not hidden
        let mut bad = whole.clone();
        bad[10] ^= 1;
        assert!(!repair(&mut bad, &[3, 4], 48, 1));
        // and the first root alpha^0 just the same
        let mut w0: Vec<u8> = data.iter().copied().chain(parity_from(&data, 48, 0)).collect();
        let w0_whole = w0.clone();
        w0[0] = 1;
        w0[254] = 2;
        assert!(repair(&mut w0, &[0, 254], 48, 0));
        assert_eq!(w0, w0_whole);
    }

    #[test]
    fn codeword_has_the_roots() {
        let data: Vec<u8> = (0..188).map(|i| (i * 13 + 5) as u8).collect();
        let p = parity(&data, 16);
        let cw: Vec<u8> = data.iter().chain(p.iter()).copied().collect();
        for i in 0..16 {
            let x = gf().exp[i];
            let acc = cw.iter().fold(0u8, |acc, &c| mul(acc, x) ^ c);
            assert_eq!(acc, 0, "root {i}");
        }
    }
}
