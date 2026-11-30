//! Reed-Solomon RS(120,110), shortened from RS(255,245) over GF(2^8) with x^8+x^4+x^3+x^2+1 (0x11D),
//! first consecutive root alpha^0: the outer code of DAB+ superframes (TS 102 563 clause 6).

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

/// Generator polynomial (x - a^0)(x - a^1)...(x - a^9), highest degree first.
fn generator() -> &'static [u8; 11] {
    static G: std::sync::OnceLock<[u8; 11]> = std::sync::OnceLock::new();
    G.get_or_init(|| {
        let mut p = vec![1u8];
        for i in 0..10 {
            let root = gf().exp[i];
            let mut next = vec![0u8; p.len() + 1];
            for (j, &c) in p.iter().enumerate() {
                next[j] ^= c;
                next[j + 1] ^= mul(c, root);
            }
            p = next;
        }
        let mut out = [0u8; 11];
        out.copy_from_slice(&p);
        out
    })
}

/// Parity of 110 data bytes.
pub fn parity(data: &[u8; 110]) -> [u8; 10] {
    let g = generator();
    let mut r = [0u8; 10];
    for &d in data {
        let f = d ^ r[0];
        for i in 0..9 {
            r[i] = r[i + 1] ^ mul(f, g[i + 1]);
        }
        r[9] = mul(f, g[10]);
    }
    r
}

/// Protect a superframe of `n` * 120 bytes in place: n codewords, codeword `row` made of the bytes
/// at `n * col + row` (virtual interleaving), parity in columns 110..119.
pub fn rs_120_110(sf: &mut [u8], n: usize) {
    let mut d = [0u8; 110];
    for row in 0..n {
        for (col, b) in d.iter_mut().enumerate() {
            *b = sf[n * col + row];
        }
        let p = parity(&d);
        for (k, b) in p.iter().enumerate() {
            sf[n * (110 + k) + row] = *b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A codeword evaluated at every root of the generator is zero.
    #[test]
    fn codeword_has_the_roots() {
        let data: [u8; 110] = std::array::from_fn(|i| (i * 31 + 7) as u8);
        let p = parity(&data);
        let cw: Vec<u8> = data.iter().chain(p.iter()).copied().collect();
        for i in 0..10 {
            let x = gf().exp[i];
            let mut acc = 0u8;
            for &c in &cw {
                acc = mul(acc, x) ^ c;
            }
            assert_eq!(acc, 0, "root {i}");
        }
    }
}
